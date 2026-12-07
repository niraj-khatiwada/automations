// AutomationsCleanMic
//
// Pure input-only CoreAudio AudioServerPlugIn virtual microphone exposing
// "fast-dpdfnet Clean Mic" (1 channel Float32, 44100 / 48000 Hz).
// Automations pushes denoised PCM directly via 'cmpa' into a lock-free ring
// buffer; dictation/meeting apps (including AUVoiceProcessor / Hex) read it
// as a pure hardware-style microphone with zero tap/reference side effects.

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreAudioTypes/CoreAudioTypes.h>
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>
#include <mach/mach_time.h>
#include <os/lock.h>
#include <os/log.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

enum {
    kObjectID_PlugIn        = kAudioObjectPlugInObject,
    kObjectID_Device        = 2,
    kObjectID_Stream_Input  = 3,
};

enum {
    kAudioCleanMicPropertyActive       = 'cmac', // CFBoolean (settable) - show/hide device & watchdog arm
    kAudioCleanMicPropertyHeartbeat    = 'cmhb', // CFBoolean / CFNumber (settable) - keepalive ping
    kAudioCleanMicPropertyInputReaders = 'cmir', // CFNumber SInt32 (read-only) - active input reader count
    kAudioCleanMicPropertyVersion      = 'cmvr', // CFString (read-only) - driver ABI version ("7")
    kAudioCleanMicPropertyDeviceName   = 'cmnm', // CFString (settable) - dynamic display name for device
    kAudioCleanMicPropertyPushAudio    = 'cmpa', // CFData (settable) - push Float32 denoised mono frames
};

#define kPlugIn_FactoryUUID \
    CFUUIDGetConstantUUIDWithBytes(NULL, \
        0x7E, 0x8B, 0x4A, 0x12, 0x3D, 0x5C, 0x4F, 0x90, \
        0x9A, 0x61, 0xC2, 0xE7, 0xD4, 0xB1, 0x09, 0x8A)

#define kAutomationsBundleID CFSTR("com.nirajkhatiwada.ai-automations")
#define kDriverVersion       CFSTR("7")
#define kDevice_Name         CFSTR("fast-dpdfnet Clean Mic")
#define kDevice_Manufacturer CFSTR("Automations")
#define kDevice_UID          CFSTR("com.nirajkhatiwada.ai-automations.clean-mic")
#define kDevice_ModelUID     CFSTR("com.nirajkhatiwada.ai-automations.clean-mic.model")

#define kNumChannels              1
#define kRingBufferFrames         32768
#define kRingBufferMask           (kRingBufferFrames - 1)
#define kZeroTimeStampPeriod      16384
#define kMaxBufferedFrames        4800
#define kMinBufferFrames          64
#define kMaxBufferFrames          4096
#define kMaxClients               64
#define kHeartbeatTimeoutNs       (15000000000ULL) // 15.0 s -> auto-hide device if Automations is killed
#define kReadInputIdleTimeoutNs   (1500000000ULL) // 1.5 s grace after last ReadInput IO cycle
#define kStartIoStartupWindowNs   (900000000ULL)  // 900 ms initial window after StartIO before requiring ReadInput

static const Float64 kSupportedSampleRates[] = { 44100.0, 48000.0 };
#define kNumSupportedSampleRates (sizeof(kSupportedSampleRates) / sizeof(kSupportedSampleRates[0]))

static const AudioServerPlugInCustomPropertyInfo kPlugInCustomProperties[] = {
    {
        kAudioCleanMicPropertyActive,
        kAudioServerPlugInCustomPropertyDataTypeCFPropertyList,
        kAudioServerPlugInCustomPropertyDataTypeNone,
    },
    {
        kAudioCleanMicPropertyHeartbeat,
        kAudioServerPlugInCustomPropertyDataTypeCFPropertyList,
        kAudioServerPlugInCustomPropertyDataTypeNone,
    },
    {
        kAudioCleanMicPropertyInputReaders,
        kAudioServerPlugInCustomPropertyDataTypeCFPropertyList,
        kAudioServerPlugInCustomPropertyDataTypeNone,
    },
    {
        kAudioCleanMicPropertyVersion,
        kAudioServerPlugInCustomPropertyDataTypeCFString,
        kAudioServerPlugInCustomPropertyDataTypeNone,
    },
    {
        kAudioCleanMicPropertyDeviceName,
        kAudioServerPlugInCustomPropertyDataTypeCFString,
        kAudioServerPlugInCustomPropertyDataTypeNone,
    },
    {
        kAudioCleanMicPropertyPushAudio,
        kAudioServerPlugInCustomPropertyDataTypeCFPropertyList,
        kAudioServerPlugInCustomPropertyDataTypeNone,
    },
};

typedef struct {
    Boolean used;
    UInt32 clientID;
    pid_t pid;
    Boolean isController;
    Boolean ioStarted;
    Boolean willReadInput;
    Boolean willWriteMix;
    uint64_t startedAtNs;
} ClientSlot;

// Plug-in state (singleton)
static AudioServerPlugInHostRef gHost = NULL;
static os_unfair_lock gStateLock = OS_UNFAIR_LOCK_INIT;
static UInt32 gRefCount = 0;

static Boolean gDeviceActive = false;
static CFStringRef gDynamicDeviceName = NULL;
static pid_t gControllerPid = 0;
static uint64_t gLastHeartbeatNs = 0;
static ClientSlot gClients[kMaxClients];
static SInt32 gCachedReaderCount = 0;
static atomic_bool gReadInputObserved = false;
static atomic_uint_fast64_t gLastReadInputNs = 0;

static dispatch_queue_t gNotifyQueue = NULL;
static dispatch_source_t gWatchdogTimer = NULL;

static Float64 gSampleRate = 48000.0;
static UInt32 gIOClientCount = 0;
static Boolean gInputStreamActive = true;

// Clock & lock-free SPSC audio push ring state
static UInt64 gAnchorHostTime = 0;
static Float64 gHostTicksPerFrame = 0.0;
static UInt64 gClockSeed = 1;
static os_unfair_lock gPushLock = OS_UNFAIR_LOCK_INIT;
static uint64_t gLastPushHeartbeatNs = 0;
static Float32 gRingBuffer[kRingBufferFrames * kNumChannels];
static atomic_uint_fast64_t gFifoWriteIdx = 0;
static atomic_uint_fast64_t gFifoReadIdx = 0;
static atomic_bool gFifoPrimed = false;

static mach_timebase_info_data_t gTimebaseInfo = { 0, 0 };

static os_log_t cm_log(void) {
    static os_log_t log = NULL;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        log = os_log_create("com.nirajkhatiwada.ai-automations.clean-mic-driver", "hal");
    });
    return log;
}

static uint64_t monotonicNs(void) {
    if (gTimebaseInfo.denom == 0) {
        mach_timebase_info(&gTimebaseInfo);
    }
    __uint128_t ticks = (__uint128_t)mach_absolute_time();
    return (uint64_t)((ticks * gTimebaseInfo.numer) / gTimebaseInfo.denom);
}

static Float64 hostTicksPerSecond(void) {
    if (gTimebaseInfo.denom == 0) {
        mach_timebase_info(&gTimebaseInfo);
    }
    Float64 nanosPerTick = (Float64)gTimebaseInfo.numer / (Float64)gTimebaseInfo.denom;
    return 1000000000.0 / nanosPerTick;
}

static CFStringRef copyCurrentDeviceName(void) {
    os_unfair_lock_lock(&gStateLock);
    CFStringRef name = gDynamicDeviceName ? gDynamicDeviceName : kDevice_Name;
    CFRetain(name);
    os_unfair_lock_unlock(&gStateLock);
    return name;
}

static void notifyDeviceNameChangedAsync(void) {
    dispatch_queue_t q = gNotifyQueue;
    if (!q) return;
    dispatch_async(q, ^{
        os_unfair_lock_lock(&gStateLock);
        AudioServerPlugInHostRef host = gHost;
        os_unfair_lock_unlock(&gStateLock);
        if (!host) return;
        AudioObjectPropertyAddress addr = {
            kAudioObjectPropertyName,
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain,
        };
        host->PropertiesChanged(host, kObjectID_Device, 1, &addr);
    });
}

static void notifyPlugInSelectorsAsync(AudioObjectPropertySelector s1, AudioObjectPropertySelector s2) {
    dispatch_queue_t q = gNotifyQueue;
    if (!q) return;
    dispatch_async(q, ^{
        os_unfair_lock_lock(&gStateLock);
        AudioServerPlugInHostRef host = gHost;
        os_unfair_lock_unlock(&gStateLock);
        if (!host) return;
        AudioObjectPropertyAddress addrs[2] = {
            { s1, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
            { s2, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
        };
        UInt32 count = (s2 != 0) ? 2 : 1;
        host->PropertiesChanged(host, kObjectID_PlugIn, count, addrs);
    });
}

static void notifyPlugInSelectorsSync(AudioObjectPropertySelector s1, AudioObjectPropertySelector s2) {
    os_unfair_lock_lock(&gStateLock);
    AudioServerPlugInHostRef host = gHost;
    os_unfair_lock_unlock(&gStateLock);
    if (!host) return;
    AudioObjectPropertyAddress addrs[2] = {
        { s1, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
        { s2, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain },
    };
    UInt32 count = (s2 != 0) ? 2 : 1;
    host->PropertiesChanged(host, kObjectID_PlugIn, count, addrs);
}

static SInt32 countExternalStartedReadersLocked(void) {
    SInt32 count = 0;
    for (int i = 0; i < kMaxClients; i++) {
        ClientSlot* c = &gClients[i];
        if (!c->used || !c->ioStarted || c->isController) continue;
        // Count external IO clients unless they explicitly declared write-only.
        if (c->willWriteMix && !c->willReadInput) continue;
        count++;
    }
    return count;
}

static SInt32 effectiveReaderCountLocked(uint64_t nowNs) {
    SInt32 ext = countExternalStartedReadersLocked();
    Boolean activeReadInput = false;
    if (atomic_load_explicit(&gReadInputObserved, memory_order_relaxed)) {
        uint64_t lastNs = atomic_load_explicit(&gLastReadInputNs, memory_order_relaxed);
        if (lastNs > 0 && nowNs >= lastNs && (nowNs - lastNs) < kReadInputIdleTimeoutNs) {
            activeReadInput = true;
        }
    }
    if (activeReadInput) {
        return (ext > 0) ? ext : 1;
    }

    // Immediate wakeup when a new external client calls StartIO before ReadInput cycles arrive.
    SInt32 startingExt = 0;
    for (int i = 0; i < kMaxClients; i++) {
        ClientSlot* c = &gClients[i];
        if (!c->used || !c->ioStarted || c->isController) continue;
        if (c->willWriteMix && !c->willReadInput) continue;
        if (c->startedAtNs > 0 && nowNs >= c->startedAtNs && (nowNs - c->startedAtNs) < kStartIoStartupWindowNs) {
            startingExt++;
        }
    }
    return startingExt;
}

static void watchdogTick(void) {
    uint64_t nowNs = monotonicNs();
    Boolean deactivated = false;
    Boolean readerChanged = false;

    os_unfair_lock_lock(&gStateLock);
    if (gDeviceActive && gLastHeartbeatNs > 0 && nowNs > gLastHeartbeatNs
        && (nowNs - gLastHeartbeatNs) > kHeartbeatTimeoutNs) {
        gDeviceActive = false;
        gIOClientCount = 0;
        for (int i = 0; i < kMaxClients; i++) {
            gClients[i].ioStarted = false;
        }
        atomic_store_explicit(&gReadInputObserved, false, memory_order_relaxed);
        if (gCachedReaderCount != 0) {
            gCachedReaderCount = 0;
            readerChanged = true;
        }
        deactivated = true;
    } else {
        if (atomic_load_explicit(&gReadInputObserved, memory_order_relaxed)) {
            uint64_t lastNs = atomic_load_explicit(&gLastReadInputNs, memory_order_relaxed);
            if (lastNs == 0 || (nowNs > lastNs && (nowNs - lastNs) >= kReadInputIdleTimeoutNs)) {
                atomic_store_explicit(&gReadInputObserved, false, memory_order_relaxed);
            }
        }
        SInt32 currentReaders = effectiveReaderCountLocked(nowNs);
        if (currentReaders != gCachedReaderCount) {
            gCachedReaderCount = currentReaders;
            readerChanged = true;
        }
    }
    os_unfair_lock_unlock(&gStateLock);

    if (deactivated) {
        os_log_error(cm_log(), "Watchdog deactivated Clean Mic after heartbeat timeout");
        notifyPlugInSelectorsSync(kAudioPlugInPropertyDeviceList, kAudioObjectPropertyOwnedObjects);
        notifyPlugInSelectorsSync(kAudioCleanMicPropertyActive, kAudioCleanMicPropertyInputReaders);
    } else if (readerChanged) {
        os_log_info(cm_log(), "Watchdog reader count updated: %d", (int)gCachedReaderCount);
        notifyPlugInSelectorsSync(kAudioCleanMicPropertyInputReaders, 0);
    }
}

static AudioStreamBasicDescription currentASBD(Float64 sampleRate) {
    AudioStreamBasicDescription asbd;
    memset(&asbd, 0, sizeof(asbd));
    asbd.mSampleRate = sampleRate;
    asbd.mFormatID = kAudioFormatLinearPCM;
    asbd.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked;
    asbd.mBytesPerPacket = sizeof(Float32) * kNumChannels;
    asbd.mFramesPerPacket = 1;
    asbd.mBytesPerFrame = sizeof(Float32) * kNumChannels;
    asbd.mChannelsPerFrame = kNumChannels;
    asbd.mBitsPerChannel = 32;
    return asbd;
}

static AudioStreamRangedDescription rangedASBD(Float64 sampleRate) {
    AudioStreamRangedDescription r;
    r.mFormat = currentASBD(sampleRate);
    r.mSampleRateRange.mMinimum = sampleRate;
    r.mSampleRateRange.mMaximum = sampleRate;
    return r;
}

// Forward declarations for interface vtable
static HRESULT STDMETHODCALLTYPE cm_QueryInterface(void* inDriver, REFIID inUUID, LPVOID* outInterface);
static ULONG STDMETHODCALLTYPE cm_AddRef(void* inDriver);
static ULONG STDMETHODCALLTYPE cm_Release(void* inDriver);
static OSStatus STDMETHODCALLTYPE cm_Initialize(AudioServerPlugInDriverRef inDriver, AudioServerPlugInHostRef inHost);
static OSStatus STDMETHODCALLTYPE cm_CreateDevice(AudioServerPlugInDriverRef inDriver, CFDictionaryRef inDescription, const AudioServerPlugInClientInfo* inClientInfo, AudioObjectID* outDeviceObjectID);
static OSStatus STDMETHODCALLTYPE cm_DestroyDevice(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID);
static OSStatus STDMETHODCALLTYPE cm_AddDeviceClient(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, const AudioServerPlugInClientInfo* inClientInfo);
static OSStatus STDMETHODCALLTYPE cm_RemoveDeviceClient(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, const AudioServerPlugInClientInfo* inClientInfo);
static OSStatus STDMETHODCALLTYPE cm_PerformDeviceConfigurationChange(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt64 inChangeAction, void* inChangeInfo);
static OSStatus STDMETHODCALLTYPE cm_AbortDeviceConfigurationChange(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt64 inChangeAction, void* inChangeInfo);
static Boolean STDMETHODCALLTYPE cm_HasProperty(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress* inAddress);
static OSStatus STDMETHODCALLTYPE cm_IsPropertySettable(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress* inAddress, Boolean* outIsSettable);
static OSStatus STDMETHODCALLTYPE cm_GetPropertyDataSize(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress* inAddress, UInt32 inQualifierDataSize, const void* inQualifierData, UInt32* outDataSize);
static OSStatus STDMETHODCALLTYPE cm_GetPropertyData(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress* inAddress, UInt32 inQualifierDataSize, const void* inQualifierData, UInt32 inDataSize, UInt32* outDataSize, void* outData);
static OSStatus STDMETHODCALLTYPE cm_SetPropertyData(AudioServerPlugInDriverRef inDriver, AudioObjectID inObjectID, pid_t inClientProcessID, const AudioObjectPropertyAddress* inAddress, UInt32 inQualifierDataSize, const void* inQualifierData, UInt32 inDataSize, const void* inData);
static OSStatus STDMETHODCALLTYPE cm_StartIO(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID);
static OSStatus STDMETHODCALLTYPE cm_StopIO(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID);
static OSStatus STDMETHODCALLTYPE cm_GetZeroTimeStamp(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, Float64* outSampleTime, UInt64* outHostTime, UInt64* outSeed);
static OSStatus STDMETHODCALLTYPE cm_WillDoIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, UInt32 inOperationID, Boolean* outWillDo, Boolean* outWillDoInPlace);
static OSStatus STDMETHODCALLTYPE cm_BeginIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize, const AudioServerPlugInIOCycleInfo* inIOCycleInfo);
static OSStatus STDMETHODCALLTYPE cm_DoIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, AudioObjectID inStreamObjectID, UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize, const AudioServerPlugInIOCycleInfo* inIOCycleInfo, void* ioMainBuffer, void* ioSecondaryBuffer);
static OSStatus STDMETHODCALLTYPE cm_EndIOOperation(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID, UInt32 inClientID, UInt32 inOperationID, UInt32 inIOBufferFrameSize, const AudioServerPlugInIOCycleInfo* inIOCycleInfo);

static AudioServerPlugInDriverInterface gDriverInterface = {
    NULL,
    cm_QueryInterface,
    cm_AddRef,
    cm_Release,
    cm_Initialize,
    cm_CreateDevice,
    cm_DestroyDevice,
    cm_AddDeviceClient,
    cm_RemoveDeviceClient,
    cm_PerformDeviceConfigurationChange,
    cm_AbortDeviceConfigurationChange,
    cm_HasProperty,
    cm_IsPropertySettable,
    cm_GetPropertyDataSize,
    cm_GetPropertyData,
    cm_SetPropertyData,
    cm_StartIO,
    cm_StopIO,
    cm_GetZeroTimeStamp,
    cm_WillDoIOOperation,
    cm_BeginIOOperation,
    cm_DoIOOperation,
    cm_EndIOOperation,
};

static AudioServerPlugInDriverInterface* gDriverInterfacePtr = &gDriverInterface;
static AudioServerPlugInDriverRef gDriverRef = &gDriverInterfacePtr;

__attribute__((visibility("default")))
void* AutomationsCleanMicFactory(CFAllocatorRef allocator, CFUUIDRef requestedTypeUUID) {
    (void)allocator;
    if (CFEqual(requestedTypeUUID, kAudioServerPlugInTypeUUID)) {
        cm_AddRef(gDriverRef);
        return gDriverRef;
    }
    return NULL;
}

static HRESULT STDMETHODCALLTYPE cm_QueryInterface(void* inDriver, REFIID inUUID, LPVOID* outInterface) {
    if (!outInterface) {
        return E_POINTER;
    }
    *outInterface = NULL;
    CFUUIDRef requested = CFUUIDCreateFromUUIDBytes(NULL, inUUID);
    Boolean match = CFEqual(requested, IUnknownUUID) || CFEqual(requested, kAudioServerPlugInDriverInterfaceUUID);
    CFRelease(requested);
    if (match) {
        cm_AddRef(inDriver);
        *outInterface = gDriverRef;
        return S_OK;
    }
    return E_NOINTERFACE;
}

static ULONG STDMETHODCALLTYPE cm_AddRef(void* inDriver) {
    (void)inDriver;
    os_unfair_lock_lock(&gStateLock);
    UInt32 count = ++gRefCount;
    os_unfair_lock_unlock(&gStateLock);
    return count;
}

static ULONG STDMETHODCALLTYPE cm_Release(void* inDriver) {
    (void)inDriver;
    os_unfair_lock_lock(&gStateLock);
    UInt32 count = gRefCount > 0 ? --gRefCount : 0;
    os_unfair_lock_unlock(&gStateLock);
    return count;
}

static OSStatus STDMETHODCALLTYPE cm_Initialize(AudioServerPlugInDriverRef inDriver, AudioServerPlugInHostRef inHost) {
    (void)inDriver;
    os_unfair_lock_lock(&gStateLock);
    gHost = inHost;
    gHostTicksPerFrame = hostTicksPerSecond() / gSampleRate;
    gDeviceActive = false;
    gControllerPid = 0;
    gLastHeartbeatNs = 0;
    gCachedReaderCount = 0;
    memset(gClients, 0, sizeof(gClients));
    atomic_store_explicit(&gReadInputObserved, false, memory_order_relaxed);
    atomic_store_explicit(&gLastReadInputNs, 0, memory_order_relaxed);
    if (!gNotifyQueue) {
        gNotifyQueue = dispatch_queue_create("com.nirajkhatiwada.ai-automations.clean-mic.notify", DISPATCH_QUEUE_SERIAL);
    }
    if (!gWatchdogTimer && gNotifyQueue) {
        gWatchdogTimer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, gNotifyQueue);
        dispatch_source_set_timer(
            gWatchdogTimer,
            dispatch_time(DISPATCH_TIME_NOW, 400ULL * NSEC_PER_MSEC),
            400ULL * NSEC_PER_MSEC,
            50ULL * NSEC_PER_MSEC
        );
        dispatch_source_set_event_handler(gWatchdogTimer, ^{
            watchdogTick();
        });
        dispatch_resume(gWatchdogTimer);
    }
    os_unfair_lock_unlock(&gStateLock);
    os_log_info(cm_log(), "Initialized AutomationsCleanMic driver v%{public}@", kDriverVersion);
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_CreateDevice(
    AudioServerPlugInDriverRef inDriver,
    CFDictionaryRef inDescription,
    const AudioServerPlugInClientInfo* inClientInfo,
    AudioObjectID* outDeviceObjectID
) {
    (void)inDriver; (void)inDescription; (void)inClientInfo; (void)outDeviceObjectID;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus STDMETHODCALLTYPE cm_DestroyDevice(AudioServerPlugInDriverRef inDriver, AudioObjectID inDeviceObjectID) {
    (void)inDriver; (void)inDeviceObjectID;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus STDMETHODCALLTYPE cm_AddDeviceClient(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    const AudioServerPlugInClientInfo* inClientInfo
) {
    (void)inDriver;
    if (inDeviceObjectID != kObjectID_Device || !inClientInfo) return noErr;

    Boolean isController = false;
    if (inClientInfo->mBundleID != NULL) {
        isController = CFEqual(inClientInfo->mBundleID, kAutomationsBundleID);
    } else {
        os_unfair_lock_lock(&gStateLock);
        isController = (gControllerPid > 0 && inClientInfo->mProcessID == gControllerPid);
        os_unfair_lock_unlock(&gStateLock);
    }

    os_unfair_lock_lock(&gStateLock);
    int emptyIdx = -1;
    for (int i = 0; i < kMaxClients; i++) {
        if (gClients[i].used && gClients[i].clientID == inClientInfo->mClientID) {
            gClients[i].pid = inClientInfo->mProcessID;
            gClients[i].isController = isController;
            os_unfair_lock_unlock(&gStateLock);
            return noErr;
        }
        if (!gClients[i].used && emptyIdx < 0) emptyIdx = i;
    }
    if (emptyIdx >= 0) {
        gClients[emptyIdx].used = true;
        gClients[emptyIdx].clientID = inClientInfo->mClientID;
        gClients[emptyIdx].pid = inClientInfo->mProcessID;
        gClients[emptyIdx].isController = isController;
        gClients[emptyIdx].ioStarted = false;
        gClients[emptyIdx].willReadInput = false;
        gClients[emptyIdx].willWriteMix = false;
    }
    os_unfair_lock_unlock(&gStateLock);
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_RemoveDeviceClient(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    const AudioServerPlugInClientInfo* inClientInfo
) {
    (void)inDriver;
    if (inDeviceObjectID != kObjectID_Device || !inClientInfo) return noErr;

    uint64_t nowNs = monotonicNs();
    Boolean readerChanged = false;
    os_unfair_lock_lock(&gStateLock);
    SInt32 prevExt = countExternalStartedReadersLocked();
    for (int i = 0; i < kMaxClients; i++) {
        if (gClients[i].used && gClients[i].clientID == inClientInfo->mClientID) {
            if (gClients[i].ioStarted && gIOClientCount > 0) {
                gIOClientCount--;
            }
            memset(&gClients[i], 0, sizeof(gClients[i]));
            break;
        }
    }
    SInt32 newExt = countExternalStartedReadersLocked();
    if (prevExt > 0 && newExt == 0) {
        atomic_store_explicit(&gReadInputObserved, false, memory_order_relaxed);
    }
    if (gIOClientCount == 0) {
        atomic_store_explicit(&gFifoPrimed, false, memory_order_relaxed);
        uint64_t w = atomic_load_explicit(&gFifoWriteIdx, memory_order_acquire);
        atomic_store_explicit(&gFifoReadIdx, w, memory_order_release);
    }
    SInt32 current = effectiveReaderCountLocked(nowNs);
    if (current != gCachedReaderCount) {
        gCachedReaderCount = current;
        readerChanged = true;
    }
    os_unfair_lock_unlock(&gStateLock);

    if (readerChanged) {
        notifyPlugInSelectorsAsync(kAudioCleanMicPropertyInputReaders, 0);
    }
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_PerformDeviceConfigurationChange(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt64 inChangeAction,
    void* inChangeInfo
) {
    (void)inDriver; (void)inChangeInfo;
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    Boolean didRateChange = false;
    Float64 loggedRate = 0.0;
    os_unfair_lock_lock(&gStateLock);
    if (inChangeAction == 1 && inChangeInfo != NULL) {
        Float64 newRate = *(Float64*)inChangeInfo;
        gSampleRate = newRate;
        gHostTicksPerFrame = hostTicksPerSecond() / gSampleRate;
        gClockSeed++;
        didRateChange = true;
        loggedRate = newRate;
        free(inChangeInfo);
    }
    os_unfair_lock_unlock(&gStateLock);
    if (didRateChange) {
        os_log_info(cm_log(), "Applied device config change: sampleRate=%.0f Hz", loggedRate);
    }
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_AbortDeviceConfigurationChange(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt64 inChangeAction,
    void* inChangeInfo
) {
    (void)inDriver; (void)inDeviceObjectID;
    if (inChangeAction == 1 && inChangeInfo != NULL) {
        free(inChangeInfo);
    }
    return noErr;
}

static Boolean isSupportedSampleRate(Float64 rate) {
    for (size_t i = 0; i < kNumSupportedSampleRates; i++) {
        if (rate == kSupportedSampleRates[i]) {
            return true;
        }
    }
    return false;
}

// MARK: - Property Dispatch

static Boolean cm_HasPlugInProperty(const AudioObjectPropertyAddress* addr) {
    switch (addr->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioObjectPropertyManufacturer:
        case kAudioObjectPropertyOwnedObjects:
        case kAudioPlugInPropertyDeviceList:
        case kAudioPlugInPropertyTranslateUIDToDevice:
        case kAudioPlugInPropertyResourceBundle:
        case kAudioObjectPropertyCustomPropertyInfoList:
        case kAudioCleanMicPropertyActive:
        case kAudioCleanMicPropertyHeartbeat:
        case kAudioCleanMicPropertyInputReaders:
        case kAudioCleanMicPropertyVersion:
        case kAudioCleanMicPropertyDeviceName:
        case kAudioCleanMicPropertyPushAudio:
            return addr->mScope == kAudioObjectPropertyScopeGlobal
                && addr->mElement == kAudioObjectPropertyElementMain;
        default:
            return false;
    }
}

static Boolean cm_HasDeviceProperty(const AudioObjectPropertyAddress* addr) {
    switch (addr->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioObjectPropertyName:
        case kAudioObjectPropertyManufacturer:
        case kAudioDevicePropertyDeviceUID:
        case kAudioDevicePropertyModelUID:
        case kAudioDevicePropertyTransportType:
        case kAudioDevicePropertyRelatedDevices:
        case kAudioDevicePropertyClockDomain:
        case kAudioDevicePropertyDeviceIsAlive:
        case kAudioDevicePropertyDeviceIsRunning:
        case kAudioDevicePropertyLatency:
        case kAudioDevicePropertySafetyOffset:
        case kAudioDevicePropertyNominalSampleRate:
        case kAudioDevicePropertyAvailableNominalSampleRates:
        case kAudioDevicePropertyIsHidden:
        case kAudioDevicePropertyZeroTimeStampPeriod:
        case kAudioDevicePropertyClockAlgorithm:
        case kAudioDevicePropertyClockIsStable:
        case kAudioObjectPropertyControlList:
        case kAudioObjectPropertyCustomPropertyInfoList:
            return addr->mElement == kAudioObjectPropertyElementMain;
        case kAudioObjectPropertyOwnedObjects:
        case kAudioDevicePropertyStreams:
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
        case kAudioDevicePropertyPreferredChannelsForStereo:
        case kAudioDevicePropertyPreferredChannelLayout:
            return addr->mElement == kAudioObjectPropertyElementMain;
        default:
            return false;
    }
}

static Boolean cm_HasStreamProperty(const AudioObjectPropertyAddress* addr) {
    switch (addr->mSelector) {
        case kAudioObjectPropertyBaseClass:
        case kAudioObjectPropertyClass:
        case kAudioObjectPropertyOwner:
        case kAudioStreamPropertyIsActive:
        case kAudioStreamPropertyDirection:
        case kAudioStreamPropertyTerminalType:
        case kAudioStreamPropertyStartingChannel:
        case kAudioStreamPropertyLatency:
        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat:
        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats:
        case kAudioObjectPropertyCustomPropertyInfoList:
            return (addr->mScope == kAudioObjectPropertyScopeGlobal
                    || addr->mScope == kAudioObjectPropertyScopeInput)
                && addr->mElement == kAudioObjectPropertyElementMain;
        default:
            return false;
    }
}

static Boolean STDMETHODCALLTYPE cm_HasProperty(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inObjectID,
    pid_t inClientProcessID,
    const AudioObjectPropertyAddress* inAddress
) {
    (void)inDriver; (void)inClientProcessID;
    if (!inAddress) return false;
    switch (inObjectID) {
        case kObjectID_PlugIn:
            return cm_HasPlugInProperty(inAddress);
        case kObjectID_Device:
            return cm_HasDeviceProperty(inAddress);
        case kObjectID_Stream_Input:
            return cm_HasStreamProperty(inAddress);
        default:
            return false;
    }
}

static OSStatus STDMETHODCALLTYPE cm_IsPropertySettable(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inObjectID,
    pid_t inClientProcessID,
    const AudioObjectPropertyAddress* inAddress,
    Boolean* outIsSettable
) {
    (void)inDriver; (void)inClientProcessID;
    if (!inAddress || !outIsSettable) return kAudioHardwareIllegalOperationError;
    *outIsSettable = false;
    if (inObjectID == kObjectID_PlugIn
        && (inAddress->mSelector == kAudioCleanMicPropertyActive
            || inAddress->mSelector == kAudioCleanMicPropertyHeartbeat
            || inAddress->mSelector == kAudioCleanMicPropertyDeviceName
            || inAddress->mSelector == kAudioCleanMicPropertyPushAudio)) {
        *outIsSettable = true;
        return noErr;
    }

    if (inObjectID == kObjectID_Device && inAddress->mSelector == kAudioDevicePropertyNominalSampleRate) {
        *outIsSettable = true;
        return noErr;
    }
    if (inObjectID == kObjectID_Stream_Input
        && (inAddress->mSelector == kAudioStreamPropertyVirtualFormat
            || inAddress->mSelector == kAudioStreamPropertyPhysicalFormat
            || inAddress->mSelector == kAudioStreamPropertyIsActive)) {
        *outIsSettable = true;
        return noErr;
    }
    return cm_HasProperty(inDriver, inObjectID, inClientProcessID, inAddress)
        ? noErr
        : kAudioHardwareUnknownPropertyError;
}

static OSStatus STDMETHODCALLTYPE cm_GetPropertyDataSize(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inObjectID,
    pid_t inClientProcessID,
    const AudioObjectPropertyAddress* inAddress,
    UInt32 inQualifierDataSize,
    const void* inQualifierData,
    UInt32* outDataSize
) {
    (void)inDriver; (void)inClientProcessID; (void)inQualifierDataSize; (void)inQualifierData;
    if (!inAddress || !outDataSize) return kAudioHardwareIllegalOperationError;

    if (inObjectID == kObjectID_PlugIn) {
        switch (inAddress->mSelector) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
            case kAudioObjectPropertyOwner:
            case kAudioPlugInPropertyTranslateUIDToDevice:
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioPlugInPropertyDeviceList: {
                os_unfair_lock_lock(&gStateLock);
                Boolean active = gDeviceActive;
                os_unfair_lock_unlock(&gStateLock);
                *outDataSize = active ? sizeof(AudioObjectID) : 0;
                return noErr;
            }
            case kAudioObjectPropertyManufacturer:
            case kAudioPlugInPropertyResourceBundle:
            case kAudioCleanMicPropertyVersion:
            case kAudioCleanMicPropertyDeviceName:
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioCleanMicPropertyActive:
            case kAudioCleanMicPropertyHeartbeat:
                *outDataSize = sizeof(CFBooleanRef);
                return noErr;
            case kAudioCleanMicPropertyInputReaders:
                *outDataSize = sizeof(CFNumberRef);
                return noErr;
            case kAudioCleanMicPropertyPushAudio:
                *outDataSize = sizeof(CFDataRef);
                return noErr;
            case kAudioObjectPropertyCustomPropertyInfoList:
                *outDataSize = (UInt32)sizeof(kPlugInCustomProperties);
                return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Device) {
        switch (inAddress->mSelector) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
            case kAudioObjectPropertyOwner:
            case kAudioDevicePropertyTransportType:
            case kAudioDevicePropertyRelatedDevices:
            case kAudioDevicePropertyClockDomain:
            case kAudioDevicePropertyDeviceIsAlive:
            case kAudioDevicePropertyDeviceIsRunning:
            case kAudioDevicePropertyDeviceCanBeDefaultDevice:
            case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
            case kAudioDevicePropertyLatency:
            case kAudioDevicePropertySafetyOffset:
            case kAudioDevicePropertyIsHidden:
            case kAudioDevicePropertyZeroTimeStampPeriod:
            case kAudioDevicePropertyClockAlgorithm:
            case kAudioDevicePropertyClockIsStable:
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioObjectPropertyName:
            case kAudioObjectPropertyManufacturer:
            case kAudioDevicePropertyDeviceUID:
            case kAudioDevicePropertyModelUID:
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioDevicePropertyStreams:
                if (inAddress->mScope == kAudioObjectPropertyScopeGlobal
                    || inAddress->mScope == kAudioObjectPropertyScopeInput) {
                    *outDataSize = sizeof(AudioObjectID);
                } else {
                    *outDataSize = 0;
                }
                return noErr;
            case kAudioObjectPropertyControlList:
            case kAudioObjectPropertyCustomPropertyInfoList:
                *outDataSize = 0;
                return noErr;
            case kAudioDevicePropertyNominalSampleRate:
                *outDataSize = sizeof(Float64);
                return noErr;
            case kAudioDevicePropertyAvailableNominalSampleRates:
                *outDataSize = (UInt32)(kNumSupportedSampleRates * sizeof(AudioValueRange));
                return noErr;
            case kAudioDevicePropertyPreferredChannelsForStereo:
                *outDataSize = 2 * sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyPreferredChannelLayout:
                *outDataSize = offsetof(AudioChannelLayout, mChannelDescriptions)
                    + kNumChannels * sizeof(AudioChannelDescription);
                return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Stream_Input) {
        switch (inAddress->mSelector) {
            case kAudioObjectPropertyBaseClass:
            case kAudioObjectPropertyClass:
            case kAudioObjectPropertyOwner:
            case kAudioStreamPropertyIsActive:
            case kAudioStreamPropertyDirection:
            case kAudioStreamPropertyTerminalType:
            case kAudioStreamPropertyStartingChannel:
            case kAudioStreamPropertyLatency:
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioStreamPropertyVirtualFormat:
            case kAudioStreamPropertyPhysicalFormat:
                *outDataSize = sizeof(AudioStreamBasicDescription);
                return noErr;
            case kAudioStreamPropertyAvailableVirtualFormats:
            case kAudioStreamPropertyAvailablePhysicalFormats:
                *outDataSize = (UInt32)(kNumSupportedSampleRates * sizeof(AudioStreamRangedDescription));
                return noErr;
            case kAudioObjectPropertyCustomPropertyInfoList:
                *outDataSize = 0;
                return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    return kAudioHardwareBadObjectError;
}

static OSStatus STDMETHODCALLTYPE cm_GetPropertyData(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inObjectID,
    pid_t inClientProcessID,
    const AudioObjectPropertyAddress* inAddress,
    UInt32 inQualifierDataSize,
    const void* inQualifierData,
    UInt32 inDataSize,
    UInt32* outDataSize,
    void* outData
) {
    (void)inDriver; (void)inClientProcessID;
    if (!inAddress || !outDataSize || (!outData && inDataSize > 0)) {
        return kAudioHardwareIllegalOperationError;
    }

    if (inObjectID == kObjectID_PlugIn) {
        switch (inAddress->mSelector) {
            case kAudioObjectPropertyBaseClass:
                if (inDataSize < sizeof(AudioClassID)) return kAudioHardwareBadPropertySizeError;
                *(AudioClassID*)outData = kAudioObjectClassID;
                *outDataSize = sizeof(AudioClassID);
                return noErr;
            case kAudioObjectPropertyClass:
                if (inDataSize < sizeof(AudioClassID)) return kAudioHardwareBadPropertySizeError;
                *(AudioClassID*)outData = kAudioPlugInClassID;
                *outDataSize = sizeof(AudioClassID);
                return noErr;
            case kAudioObjectPropertyOwner:
                if (inDataSize < sizeof(AudioObjectID)) return kAudioHardwareBadPropertySizeError;
                *(AudioObjectID*)outData = kAudioObjectUnknown;
                *outDataSize = sizeof(AudioObjectID);
                return noErr;
            case kAudioObjectPropertyManufacturer:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = kDevice_Manufacturer;
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioPlugInPropertyDeviceList: {
                os_unfair_lock_lock(&gStateLock);
                Boolean active = gDeviceActive;
                os_unfair_lock_unlock(&gStateLock);
                if (!active) {
                    *outDataSize = 0;
                    return noErr;
                }
                if (inDataSize < sizeof(AudioObjectID)) return kAudioHardwareBadPropertySizeError;
                *(AudioObjectID*)outData = kObjectID_Device;
                *outDataSize = sizeof(AudioObjectID);
                return noErr;
            }
            case kAudioPlugInPropertyTranslateUIDToDevice: {
                if (inDataSize < sizeof(AudioObjectID)
                    || inQualifierDataSize != sizeof(CFStringRef)
                    || !inQualifierData) {
                    return kAudioHardwareBadPropertySizeError;
                }
                CFStringRef uid = *(const CFStringRef*)inQualifierData;
                os_unfair_lock_lock(&gStateLock);
                Boolean active = gDeviceActive;
                os_unfair_lock_unlock(&gStateLock);
                *(AudioObjectID*)outData = (active && uid && CFEqual(uid, kDevice_UID))
                    ? kObjectID_Device
                    : kAudioObjectUnknown;
                *outDataSize = sizeof(AudioObjectID);
                return noErr;
            }
            case kAudioPlugInPropertyResourceBundle:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = CFSTR("");
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioCleanMicPropertyVersion:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = kDriverVersion;
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioCleanMicPropertyDeviceName:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = copyCurrentDeviceName();
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioCleanMicPropertyActive:
            case kAudioCleanMicPropertyHeartbeat: {
                if (inDataSize < sizeof(CFBooleanRef)) return kAudioHardwareBadPropertySizeError;
                Boolean val = true;
                if (inAddress->mSelector == kAudioCleanMicPropertyActive) {
                    os_unfair_lock_lock(&gStateLock);
                    val = gDeviceActive;
                    os_unfair_lock_unlock(&gStateLock);
                }
                *(CFBooleanRef*)outData = val ? kCFBooleanTrue : kCFBooleanFalse;
                *outDataSize = sizeof(CFBooleanRef);
                return noErr;
            }
            case kAudioCleanMicPropertyInputReaders: {
                if (inDataSize < sizeof(CFNumberRef)) return kAudioHardwareBadPropertySizeError;
                uint64_t nowNs = monotonicNs();
                os_unfair_lock_lock(&gStateLock);
                SInt32 count = effectiveReaderCountLocked(nowNs);
                os_unfair_lock_unlock(&gStateLock);
                CFNumberRef num = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &count);
                if (!num) return kAudioHardwareUnspecifiedError;
                *(CFNumberRef*)outData = num;
                *outDataSize = sizeof(CFNumberRef);
                return noErr;
            }
            case kAudioCleanMicPropertyPushAudio: {
                if (inDataSize < sizeof(CFDataRef)) return kAudioHardwareBadPropertySizeError;
                CFDataRef empty = CFDataCreate(kCFAllocatorDefault, NULL, 0);
                if (!empty) return kAudioHardwareUnspecifiedError;
                *(CFDataRef*)outData = empty;
                *outDataSize = sizeof(CFDataRef);
                return noErr;
            }
            case kAudioObjectPropertyCustomPropertyInfoList: {
                UInt32 total = (UInt32)sizeof(kPlugInCustomProperties);
                UInt32 toCopy = (inDataSize < total) ? inDataSize : total;
                if (toCopy > 0 && outData) {
                    memcpy(outData, kPlugInCustomProperties, toCopy);
                }
                *outDataSize = toCopy;
                return noErr;
            }
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Device) {
        os_unfair_lock_lock(&gStateLock);
        Float64 rate = gSampleRate;
        UInt32 clients = gIOClientCount;
        os_unfair_lock_unlock(&gStateLock);

        switch (inAddress->mSelector) {
            case kAudioObjectPropertyBaseClass:
                if (inDataSize < sizeof(AudioClassID)) return kAudioHardwareBadPropertySizeError;
                *(AudioClassID*)outData = kAudioObjectClassID;
                *outDataSize = sizeof(AudioClassID);
                return noErr;
            case kAudioObjectPropertyClass:
                if (inDataSize < sizeof(AudioClassID)) return kAudioHardwareBadPropertySizeError;
                *(AudioClassID*)outData = kAudioDeviceClassID;
                *outDataSize = sizeof(AudioClassID);
                return noErr;
            case kAudioObjectPropertyOwner:
                if (inDataSize < sizeof(AudioObjectID)) return kAudioHardwareBadPropertySizeError;
                *(AudioObjectID*)outData = kObjectID_PlugIn;
                *outDataSize = sizeof(AudioObjectID);
                return noErr;
            case kAudioObjectPropertyName:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = copyCurrentDeviceName();
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioObjectPropertyManufacturer:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = kDevice_Manufacturer;
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioDevicePropertyDeviceUID:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = kDevice_UID;
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioDevicePropertyModelUID:
                if (inDataSize < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError;
                *(CFStringRef*)outData = kDevice_ModelUID;
                *outDataSize = sizeof(CFStringRef);
                return noErr;
            case kAudioDevicePropertyTransportType:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = kAudioDeviceTransportTypeVirtual;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyRelatedDevices:
                if (inDataSize < sizeof(AudioObjectID)) return kAudioHardwareBadPropertySizeError;
                *(AudioObjectID*)outData = kObjectID_Device;
                *outDataSize = sizeof(AudioObjectID);
                return noErr;
            case kAudioDevicePropertyClockDomain:
            case kAudioDevicePropertyLatency:
            case kAudioDevicePropertySafetyOffset:
            case kAudioDevicePropertyIsHidden:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = 0;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyDeviceIsAlive:
            case kAudioDevicePropertyClockIsStable:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = 1;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyDeviceIsRunning:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = (clients > 0) ? 1 : 0;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyDeviceCanBeDefaultDevice:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                // Allow as default input (microphone), but never hijack system output.
                *(UInt32*)outData = (inAddress->mScope == kAudioObjectPropertyScopeOutput) ? 0 : 1;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = 0;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyZeroTimeStampPeriod:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = kZeroTimeStampPeriod;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyClockAlgorithm:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = kAudioDeviceClockAlgorithm12PtMovingWindowAverage;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioObjectPropertyOwnedObjects:
            case kAudioDevicePropertyStreams: {
                AudioObjectID* list = (AudioObjectID*)outData;
                if (inAddress->mScope == kAudioObjectPropertyScopeGlobal
                    || inAddress->mScope == kAudioObjectPropertyScopeInput) {
                    if (inDataSize < sizeof(AudioObjectID)) return kAudioHardwareBadPropertySizeError;
                    list[0] = kObjectID_Stream_Input;
                    *outDataSize = sizeof(AudioObjectID);
                } else {
                    *outDataSize = 0;
                }
                return noErr;
            }
            case kAudioObjectPropertyControlList:
            case kAudioObjectPropertyCustomPropertyInfoList:
                *outDataSize = 0;
                return noErr;
            case kAudioDevicePropertyNominalSampleRate:
                if (inDataSize < sizeof(Float64)) return kAudioHardwareBadPropertySizeError;
                *(Float64*)outData = rate;
                *outDataSize = sizeof(Float64);
                return noErr;
            case kAudioDevicePropertyAvailableNominalSampleRates: {
                UInt32 count = inDataSize / sizeof(AudioValueRange);
                if (count > kNumSupportedSampleRates) count = (UInt32)kNumSupportedSampleRates;
                AudioValueRange* ranges = (AudioValueRange*)outData;
                for (UInt32 i = 0; i < count; i++) {
                    ranges[i].mMinimum = kSupportedSampleRates[i];
                    ranges[i].mMaximum = kSupportedSampleRates[i];
                }
                *outDataSize = count * sizeof(AudioValueRange);
                return noErr;
            }
            case kAudioDevicePropertyPreferredChannelsForStereo:
                if (inDataSize < 2 * sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                ((UInt32*)outData)[0] = 1;
                ((UInt32*)outData)[1] = 1;
                *outDataSize = 2 * sizeof(UInt32);
                return noErr;
            case kAudioDevicePropertyPreferredChannelLayout: {
                UInt32 needed = offsetof(AudioChannelLayout, mChannelDescriptions)
                    + kNumChannels * sizeof(AudioChannelDescription);
                if (inDataSize < needed) return kAudioHardwareBadPropertySizeError;
                AudioChannelLayout* layout = (AudioChannelLayout*)outData;
                memset(layout, 0, needed);
                layout->mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
                layout->mNumberChannelDescriptions = kNumChannels;
                layout->mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Mono;
                *outDataSize = needed;
                return noErr;
            }
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    if (inObjectID == kObjectID_Stream_Input) {
        os_unfair_lock_lock(&gStateLock);
        Float64 rate = gSampleRate;
        Boolean active = gInputStreamActive;
        os_unfair_lock_unlock(&gStateLock);

        switch (inAddress->mSelector) {
            case kAudioObjectPropertyBaseClass:
                if (inDataSize < sizeof(AudioClassID)) return kAudioHardwareBadPropertySizeError;
                *(AudioClassID*)outData = kAudioObjectClassID;
                *outDataSize = sizeof(AudioClassID);
                return noErr;
            case kAudioObjectPropertyClass:
                if (inDataSize < sizeof(AudioClassID)) return kAudioHardwareBadPropertySizeError;
                *(AudioClassID*)outData = kAudioStreamClassID;
                *outDataSize = sizeof(AudioClassID);
                return noErr;
            case kAudioObjectPropertyOwner:
                if (inDataSize < sizeof(AudioObjectID)) return kAudioHardwareBadPropertySizeError;
                *(AudioObjectID*)outData = kObjectID_Device;
                *outDataSize = sizeof(AudioObjectID);
                return noErr;
            case kAudioStreamPropertyIsActive:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = active ? 1 : 0;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioStreamPropertyDirection:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = 1;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioStreamPropertyTerminalType:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = kAudioStreamTerminalTypeMicrophone;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioStreamPropertyStartingChannel:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = 1;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioStreamPropertyLatency:
                if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                *(UInt32*)outData = 0;
                *outDataSize = sizeof(UInt32);
                return noErr;
            case kAudioStreamPropertyVirtualFormat:
            case kAudioStreamPropertyPhysicalFormat:
                if (inDataSize < sizeof(AudioStreamBasicDescription)) return kAudioHardwareBadPropertySizeError;
                *(AudioStreamBasicDescription*)outData = currentASBD(rate);
                *outDataSize = sizeof(AudioStreamBasicDescription);
                return noErr;
            case kAudioStreamPropertyAvailableVirtualFormats:
            case kAudioStreamPropertyAvailablePhysicalFormats: {
                UInt32 count = inDataSize / sizeof(AudioStreamRangedDescription);
                if (count > kNumSupportedSampleRates) count = (UInt32)kNumSupportedSampleRates;
                AudioStreamRangedDescription* list = (AudioStreamRangedDescription*)outData;
                for (UInt32 i = 0; i < count; i++) {
                    list[i] = rangedASBD(kSupportedSampleRates[i]);
                }
                *outDataSize = count * sizeof(AudioStreamRangedDescription);
                return noErr;
            }
            case kAudioObjectPropertyCustomPropertyInfoList:
                *outDataSize = 0;
                return noErr;
            default:
                return kAudioHardwareUnknownPropertyError;
        }
    }

    return kAudioHardwareBadObjectError;
}

static OSStatus STDMETHODCALLTYPE cm_SetPropertyData(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inObjectID,
    pid_t inClientProcessID,
    const AudioObjectPropertyAddress* inAddress,
    UInt32 inQualifierDataSize,
    const void* inQualifierData,
    UInt32 inDataSize,
    const void* inData
) {
    (void)inDriver; (void)inClientProcessID; (void)inQualifierDataSize; (void)inQualifierData;
    if (!inAddress || !inData) return kAudioHardwareIllegalOperationError;

    if (inObjectID == kObjectID_PlugIn) {
        if (inAddress->mSelector == kAudioCleanMicPropertyActive) {
            if (inDataSize < sizeof(CFTypeRef)) return kAudioHardwareBadPropertySizeError;
            CFTypeRef cfVal = *(const CFTypeRef*)inData;
            if (!cfVal) return kAudioHardwareIllegalOperationError;
            Boolean nextActive = false;
            if (CFGetTypeID(cfVal) == CFBooleanGetTypeID()) {
                nextActive = CFBooleanGetValue((CFBooleanRef)cfVal);
            } else if (CFGetTypeID(cfVal) == CFNumberGetTypeID()) {
                SInt32 num = 0;
                CFNumberGetValue((CFNumberRef)cfVal, kCFNumberSInt32Type, &num);
                nextActive = (num != 0);
            } else {
                return kAudioHardwareIllegalOperationError;
            }

            uint64_t nowNs = monotonicNs();
            Boolean activeChanged = false;
            Boolean readerChanged = false;
            os_unfair_lock_lock(&gStateLock);
            gControllerPid = inClientProcessID;
            gLastHeartbeatNs = nowNs;
            if (nextActive != gDeviceActive) {
                gDeviceActive = nextActive;
                activeChanged = true;
                if (!nextActive) {
                    gIOClientCount = 0;
                    for (int i = 0; i < kMaxClients; i++) {
                        gClients[i].ioStarted = false;
                    }
                    atomic_store_explicit(&gReadInputObserved, false, memory_order_relaxed);
                    atomic_store_explicit(&gLastReadInputNs, 0, memory_order_relaxed);
                    if (gCachedReaderCount != 0) {
                        gCachedReaderCount = 0;
                        readerChanged = true;
                    }
                }
            }
            os_unfair_lock_unlock(&gStateLock);

            if (activeChanged) {
                os_log_info(cm_log(), "Set active=%d controllerPid=%d", (int)nextActive, (int)inClientProcessID);
                notifyPlugInSelectorsAsync(kAudioPlugInPropertyDeviceList, kAudioObjectPropertyOwnedObjects);
                notifyPlugInSelectorsAsync(
                    kAudioCleanMicPropertyActive,
                    readerChanged ? kAudioCleanMicPropertyInputReaders : 0
                );
            }
            return noErr;
        }
        if (inAddress->mSelector == kAudioCleanMicPropertyHeartbeat) {
            if (inDataSize < sizeof(CFTypeRef)) return kAudioHardwareBadPropertySizeError;
            uint64_t nowNs = monotonicNs();
            os_unfair_lock_lock(&gStateLock);
            gControllerPid = inClientProcessID;
            gLastHeartbeatNs = nowNs;
            os_unfair_lock_unlock(&gStateLock);
            return noErr;
        }
        if (inAddress->mSelector == kAudioCleanMicPropertyDeviceName) {
            if (inDataSize < sizeof(CFTypeRef)) return kAudioHardwareBadPropertySizeError;
            CFTypeRef cfVal = *(const CFTypeRef*)inData;
            if (!cfVal || CFGetTypeID(cfVal) != CFStringGetTypeID()) {
                return kAudioHardwareIllegalOperationError;
            }
            CFStringRef incoming = (CFStringRef)cfVal;
            CFStringRef next = (CFStringGetLength(incoming) > 0)
                ? CFStringCreateCopy(kCFAllocatorDefault, incoming)
                : (CFStringRef)CFRetain(kDevice_Name);
            if (!next) return kAudioHardwareUnspecifiedError;

            Boolean nameChanged = false;
            Boolean shouldNotify = false;
            os_unfair_lock_lock(&gStateLock);
            CFStringRef current = gDynamicDeviceName ? gDynamicDeviceName : kDevice_Name;
            if (!CFEqual(current, next)) {
                if (gDynamicDeviceName) {
                    CFRelease(gDynamicDeviceName);
                }
                gDynamicDeviceName = next;
                nameChanged = true;
                shouldNotify = gDeviceActive;
            } else {
                CFRelease(next);
            }
            os_unfair_lock_unlock(&gStateLock);

            if (nameChanged) {
                os_log_info(cm_log(), "Updated device name=%{public}@ active=%d", next, (int)shouldNotify);
            }
            if (nameChanged && shouldNotify) {
                notifyDeviceNameChangedAsync();
            }
            return noErr;
        }
        if (inAddress->mSelector == kAudioCleanMicPropertyPushAudio) {
            if (inDataSize < sizeof(CFTypeRef)) return kAudioHardwareBadPropertySizeError;
            CFTypeRef cfVal = *(const CFTypeRef*)inData;
            if (!cfVal || CFGetTypeID(cfVal) != CFDataGetTypeID()) {
                return kAudioHardwareIllegalOperationError;
            }
            CFDataRef pcmData = (CFDataRef)cfVal;
            CFIndex byteLen = CFDataGetLength(pcmData);
            UInt32 frameCount = (byteLen > 0) ? (UInt32)(byteLen / (CFIndex)sizeof(Float32)) : 0;
            if (frameCount > 0) {
                const Float32* src = (const Float32*)CFDataGetBytePtr(pcmData);
                UInt32 maxChunk = kRingBufferFrames / 2;
                if (frameCount > maxChunk) {
                    src += (frameCount - maxChunk);
                    frameCount = maxChunk;
                }
                os_unfair_lock_lock(&gPushLock);
                uint64_t w = atomic_load_explicit(&gFifoWriteIdx, memory_order_relaxed);
                for (UInt32 i = 0; i < frameCount; i++) {
                    gRingBuffer[(UInt32)((w + i) & kRingBufferMask)] = src[i];
                }
                atomic_store_explicit(&gFifoWriteIdx, w + frameCount, memory_order_release);
                os_unfair_lock_unlock(&gPushLock);
            }
            uint64_t nowNs = monotonicNs();
            if (nowNs - gLastPushHeartbeatNs > 500000000ULL) {
                gLastPushHeartbeatNs = nowNs;
                os_unfair_lock_lock(&gStateLock);
                gControllerPid = inClientProcessID;
                gLastHeartbeatNs = nowNs;
                os_unfair_lock_unlock(&gStateLock);
            }
            return noErr;
        }
        return kAudioHardwareUnsupportedOperationError;
    }

    if (inObjectID == kObjectID_Device && inAddress->mSelector == kAudioDevicePropertyNominalSampleRate) {
        if (inDataSize < sizeof(Float64)) return kAudioHardwareBadPropertySizeError;
        Float64 requested = *(const Float64*)inData;
        if (!isSupportedSampleRate(requested)) {
            return kAudioDeviceUnsupportedFormatError;
        }
        os_unfair_lock_lock(&gStateLock);
        Float64 current = gSampleRate;
        AudioServerPlugInHostRef host = gHost;
        os_unfair_lock_unlock(&gStateLock);
        if (requested != current) {
            os_log_info(cm_log(), "Requested sample rate change %.0f -> %.0f Hz (pid=%d)", current, requested, (int)inClientProcessID);
            if (host) {
                Float64* info = (Float64*)malloc(sizeof(Float64));
                *info = requested;
                host->RequestDeviceConfigurationChange(host, kObjectID_Device, 1, info);
            } else {
                os_unfair_lock_lock(&gStateLock);
                gSampleRate = requested;
                gHostTicksPerFrame = hostTicksPerSecond() / gSampleRate;
                gClockSeed++;
                os_unfair_lock_unlock(&gStateLock);
            }
        }
        return noErr;
    }

    if (inObjectID == kObjectID_Stream_Input) {
        if (inAddress->mSelector == kAudioStreamPropertyIsActive) {
            if (inDataSize < sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
            Boolean val = (*(const UInt32*)inData) != 0;
            os_unfair_lock_lock(&gStateLock);
            gInputStreamActive = val;
            os_unfair_lock_unlock(&gStateLock);
            return noErr;
        }
        if (inAddress->mSelector == kAudioStreamPropertyVirtualFormat
            || inAddress->mSelector == kAudioStreamPropertyPhysicalFormat) {
            if (inDataSize < sizeof(AudioStreamBasicDescription)) return kAudioHardwareBadPropertySizeError;
            const AudioStreamBasicDescription* asbd = (const AudioStreamBasicDescription*)inData;
            if (!isSupportedSampleRate(asbd->mSampleRate)
                || asbd->mFormatID != kAudioFormatLinearPCM
                || asbd->mChannelsPerFrame != kNumChannels) {
                return kAudioDeviceUnsupportedFormatError;
            }
            AudioObjectPropertyAddress rateAddr = {
                kAudioDevicePropertyNominalSampleRate,
                kAudioObjectPropertyScopeGlobal,
                kAudioObjectPropertyElementMain
            };
            return cm_SetPropertyData(
                inDriver, kObjectID_Device, inClientProcessID, &rateAddr, 0, NULL, sizeof(Float64), &asbd->mSampleRate
            );
        }
    }

    return kAudioHardwareUnsupportedOperationError;
}

// MARK: - IO Operations

static OSStatus STDMETHODCALLTYPE cm_StartIO(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt32 inClientID
) {
    (void)inDriver;
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    uint64_t nowNs = monotonicNs();
    Boolean readerChanged = false;
    os_unfair_lock_lock(&gStateLock);
    if (gIOClientCount == 0) {
        atomic_store_explicit(&gFifoPrimed, false, memory_order_relaxed);
        uint64_t w = atomic_load_explicit(&gFifoWriteIdx, memory_order_acquire);
        uint64_t r = atomic_load_explicit(&gFifoReadIdx, memory_order_relaxed);
        if (w > r && (w - r) > kMaxBufferedFrames) {
            atomic_store_explicit(&gFifoReadIdx, w - kMaxBufferedFrames, memory_order_release);
        }
        gAnchorHostTime = mach_absolute_time();
        gHostTicksPerFrame = hostTicksPerSecond() / gSampleRate;
        gClockSeed++;
    }
    gIOClientCount++;

    Boolean found = false;
    for (int i = 0; i < kMaxClients; i++) {
        if (gClients[i].used && gClients[i].clientID == inClientID) {
            gClients[i].ioStarted = true;
            gClients[i].startedAtNs = nowNs;
            found = true;
            break;
        }
    }
    if (!found) {
        for (int i = 0; i < kMaxClients; i++) {
            if (!gClients[i].used) {
                gClients[i].used = true;
                gClients[i].clientID = inClientID;
                gClients[i].pid = 0;
                gClients[i].isController = false;
                gClients[i].ioStarted = true;
                gClients[i].willReadInput = false;
                gClients[i].willWriteMix = false;
                gClients[i].startedAtNs = nowNs;
                break;
            }
        }
    }

    SInt32 current = effectiveReaderCountLocked(nowNs);
    if (current != gCachedReaderCount) {
        gCachedReaderCount = current;
        readerChanged = true;
    }
    os_unfair_lock_unlock(&gStateLock);

    if (readerChanged) {
        os_log_info(cm_log(), "StartIO client=%u -> readers=%d", (unsigned int)inClientID, (int)current);
        notifyPlugInSelectorsAsync(kAudioCleanMicPropertyInputReaders, 0);
    }
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_StopIO(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt32 inClientID
) {
    (void)inDriver;
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    uint64_t nowNs = monotonicNs();
    Boolean readerChanged = false;
    os_unfair_lock_lock(&gStateLock);
    SInt32 prevExt = countExternalStartedReadersLocked();
    if (gIOClientCount > 0) {
        gIOClientCount--;
    }
    for (int i = 0; i < kMaxClients; i++) {
        if (gClients[i].used && gClients[i].clientID == inClientID) {
            gClients[i].ioStarted = false;
            break;
        }
    }
    SInt32 newExt = countExternalStartedReadersLocked();
    if (prevExt > 0 && newExt == 0) {
        atomic_store_explicit(&gReadInputObserved, false, memory_order_relaxed);
    }
    if (gIOClientCount == 0) {
        atomic_store_explicit(&gFifoPrimed, false, memory_order_relaxed);
        uint64_t w = atomic_load_explicit(&gFifoWriteIdx, memory_order_acquire);
        atomic_store_explicit(&gFifoReadIdx, w, memory_order_release);
    }
    SInt32 current = effectiveReaderCountLocked(nowNs);
    if (current != gCachedReaderCount) {
        gCachedReaderCount = current;
        readerChanged = true;
    }
    os_unfair_lock_unlock(&gStateLock);

    if (readerChanged) {
        os_log_info(cm_log(), "StopIO client=%u -> readers=%d", (unsigned int)inClientID, (int)current);
        notifyPlugInSelectorsAsync(kAudioCleanMicPropertyInputReaders, 0);
    }
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_GetZeroTimeStamp(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt32 inClientID,
    Float64* outSampleTime,
    UInt64* outHostTime,
    UInt64* outSeed
) {
    (void)inDriver; (void)inClientID;
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    UInt64 now = mach_absolute_time();
    Float64 ticksPerRing = gHostTicksPerFrame * (Float64)kZeroTimeStampPeriod;
    UInt64 elapsed = (now > gAnchorHostTime) ? (now - gAnchorHostTime) : 0;
    UInt64 cycles = (ticksPerRing > 0.0) ? (UInt64)((Float64)elapsed / ticksPerRing) : 0;

    *outSampleTime = (Float64)(cycles * (UInt64)kZeroTimeStampPeriod);
    *outHostTime = gAnchorHostTime + (UInt64)((Float64)cycles * ticksPerRing);
    *outSeed = gClockSeed;
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_WillDoIOOperation(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt32 inClientID,
    UInt32 inOperationID,
    Boolean* outWillDo,
    Boolean* outWillDoInPlace
) {
    (void)inDriver;
    if (inDeviceObjectID != kObjectID_Device) {
        return kAudioHardwareBadObjectError;
    }
    if (!outWillDo || !outWillDoInPlace) {
        return kAudioHardwareIllegalOperationError;
    }
    *outWillDoInPlace = true;
    *outWillDo = (inOperationID == kAudioServerPlugInIOOperationReadInput);

    uint64_t nowNs = monotonicNs();
    Boolean readerChanged = false;
    os_unfair_lock_lock(&gStateLock);
    for (int i = 0; i < kMaxClients; i++) {
        if (gClients[i].used && gClients[i].clientID == inClientID) {
            if (inOperationID == kAudioServerPlugInIOOperationReadInput) {
                gClients[i].willReadInput = true;
            } else if (inOperationID == kAudioServerPlugInIOOperationWriteMix) {
                gClients[i].willWriteMix = true;
            }
            break;
        }
    }
    SInt32 current = effectiveReaderCountLocked(nowNs);
    if (current != gCachedReaderCount) {
        gCachedReaderCount = current;
        readerChanged = true;
    }
    os_unfair_lock_unlock(&gStateLock);

    if (readerChanged) {
        notifyPlugInSelectorsAsync(kAudioCleanMicPropertyInputReaders, 0);
    }
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_BeginIOOperation(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt32 inClientID,
    UInt32 inOperationID,
    UInt32 inIOBufferFrameSize,
    const AudioServerPlugInIOCycleInfo* inIOCycleInfo
) {
    (void)inDriver; (void)inDeviceObjectID; (void)inClientID;
    (void)inOperationID; (void)inIOBufferFrameSize; (void)inIOCycleInfo;
    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_DoIOOperation(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    AudioObjectID inStreamObjectID,
    UInt32 inClientID,
    UInt32 inOperationID,
    UInt32 inIOBufferFrameSize,
    const AudioServerPlugInIOCycleInfo* inIOCycleInfo,
    void* ioMainBuffer,
    void* ioSecondaryBuffer
) {
    (void)inDriver; (void)inClientID; (void)ioSecondaryBuffer;
    if (inDeviceObjectID != kObjectID_Device || !inIOCycleInfo || !ioMainBuffer) {
        return kAudioHardwareBadObjectError;
    }

    Float32* buf = (Float32*)ioMainBuffer;

    if (inOperationID == kAudioServerPlugInIOOperationReadInput && inStreamObjectID == kObjectID_Stream_Input) {
        atomic_store_explicit(&gLastReadInputNs, monotonicNs(), memory_order_relaxed);
        if (!atomic_exchange_explicit(&gReadInputObserved, true, memory_order_acq_rel)) {
            notifyPlugInSelectorsAsync(kAudioCleanMicPropertyInputReaders, 0);
        }

        uint64_t w = atomic_load_explicit(&gFifoWriteIdx, memory_order_acquire);
        uint64_t r = atomic_load_explicit(&gFifoReadIdx, memory_order_relaxed);
        uint64_t avail = (w > r) ? (w - r) : 0;
        uint64_t maxLead = (uint64_t)kMaxBufferedFrames;
        if (inIOBufferFrameSize > 0 && (uint64_t)inIOBufferFrameSize * 8ULL > maxLead) {
            maxLead = (uint64_t)inIOBufferFrameSize * 8ULL;
        }
        if (avail > maxLead) {
            uint64_t keep = (inIOBufferFrameSize > 960) ? (uint64_t)inIOBufferFrameSize : 960ULL;
            if (keep > avail) keep = avail;
            r = w - keep;
            avail = keep;
        }

        Boolean primed = atomic_load_explicit(&gFifoPrimed, memory_order_relaxed);
        if (!primed) {
            if (avail >= (uint64_t)inIOBufferFrameSize) {
                primed = true;
                atomic_store_explicit(&gFifoPrimed, true, memory_order_relaxed);
            } else {
                memset(buf, 0, (size_t)inIOBufferFrameSize * sizeof(Float32));
                if (r != atomic_load_explicit(&gFifoReadIdx, memory_order_relaxed)) {
                    atomic_store_explicit(&gFifoReadIdx, r, memory_order_release);
                }
                return noErr;
            }
        }

        UInt32 toCopy = (avail >= (uint64_t)inIOBufferFrameSize) ? inIOBufferFrameSize : (UInt32)avail;
        for (UInt32 i = 0; i < toCopy; i++) {
            buf[i] = gRingBuffer[(UInt32)((r + i) & kRingBufferMask)];
        }
        if (toCopy < inIOBufferFrameSize) {
            memset(buf + toCopy, 0, (size_t)(inIOBufferFrameSize - toCopy) * sizeof(Float32));
            atomic_store_explicit(&gFifoPrimed, false, memory_order_relaxed);
        }
        atomic_store_explicit(&gFifoReadIdx, r + toCopy, memory_order_release);
        return noErr;
    }

    return noErr;
}

static OSStatus STDMETHODCALLTYPE cm_EndIOOperation(
    AudioServerPlugInDriverRef inDriver,
    AudioObjectID inDeviceObjectID,
    UInt32 inClientID,
    UInt32 inOperationID,
    UInt32 inIOBufferFrameSize,
    const AudioServerPlugInIOCycleInfo* inIOCycleInfo
) {
    (void)inDriver; (void)inDeviceObjectID; (void)inClientID;
    (void)inOperationID; (void)inIOBufferFrameSize; (void)inIOCycleInfo;
    return noErr;
}
