#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

enum {
    kAudioCleanMicPropertyActive       = 'cmac',
    kAudioCleanMicPropertyHeartbeat    = 'cmhb',
    kAudioCleanMicPropertyInputReaders = 'cmir',
    kAudioCleanMicPropertyVersion      = 'cmvr',
    kAudioCleanMicPropertyDeviceName   = 'cmnm',
    kAudioCleanMicPropertyPushAudio    = 'cmpa',
};

static UInt32 gDeviceListNotifyCount = 0;
static UInt32 gReaderNotifyCount = 0;

static OSStatus stub_PropertiesChanged(
    AudioServerPlugInHostRef inHost,
    AudioObjectID inObjectID,
    UInt32 inNumberAddresses,
    const AudioObjectPropertyAddress* inAddresses
) {
    (void)inHost;
    (void)inObjectID;
    for (UInt32 i = 0; i < inNumberAddresses; i++) {
        if (inAddresses[i].mSelector == kAudioPlugInPropertyDeviceList) {
            gDeviceListNotifyCount++;
        } else if (inAddresses[i].mSelector == kAudioCleanMicPropertyInputReaders) {
            gReaderNotifyCount++;
        }
    }
    return noErr;
}
static OSStatus stub_CopyFromStorage(AudioServerPlugInHostRef inHost, CFStringRef inKey, CFPropertyListRef* outData) {
    (void)inHost; (void)inKey; *outData = NULL; return kAudioHardwareUnsupportedOperationError;
}
static OSStatus stub_WriteToStorage(AudioServerPlugInHostRef inHost, CFStringRef inKey, CFPropertyListRef inData) {
    (void)inHost; (void)inKey; (void)inData; return noErr;
}
static OSStatus stub_DeleteFromStorage(AudioServerPlugInHostRef inHost, CFStringRef inKey) {
    (void)inHost; (void)inKey; return noErr;
}
static OSStatus stub_RequestConfigChange(AudioServerPlugInHostRef inHost, AudioObjectID inDeviceObjectID, UInt64 inChangeAction, void* inChangeInfo) {
    (void)inHost; (void)inDeviceObjectID; (void)inChangeAction; (void)inChangeInfo;
    return noErr;
}

static AudioServerPlugInHostInterface gStubHost = {
    stub_PropertiesChanged,
    stub_CopyFromStorage,
    stub_WriteToStorage,
    stub_DeleteFromStorage,
    stub_RequestConfigChange,
};

static SInt32 readReaderCount(AudioServerPlugInDriverRef driver) {
    AudioObjectPropertyAddress addr = {
        kAudioCleanMicPropertyInputReaders,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    CFNumberRef num = NULL;
    UInt32 size = sizeof(num);
    assert((*driver)->GetPropertyData(driver, kAudioObjectPlugInObject, 0, &addr, 0, NULL, sizeof(num), &size, &num) == noErr);
    assert(num != NULL);
    SInt32 count = -1;
    assert(CFNumberGetValue(num, kCFNumberSInt32Type, &count));
    CFRelease(num);
    return count;
}

int main(int argc, char** argv) {
    assert(argc == 2);
    CFStringRef pathStr = CFStringCreateWithCString(NULL, argv[1], kCFStringEncodingUTF8);
    CFURLRef bundleURL = CFURLCreateWithFileSystemPath(NULL, pathStr, kCFURLPOSIXPathStyle, true);
    CFRelease(pathStr);

    CFPlugInRef plugin = CFPlugInCreate(NULL, bundleURL);
    CFRelease(bundleURL);
    assert(plugin != NULL && "CFPlugInCreate failed");

    CFArrayRef factories = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    assert(factories != NULL && CFArrayGetCount(factories) == 1);
    CFUUIDRef factoryID = (CFUUIDRef)CFArrayGetValueAtIndex(factories, 0);

    IUnknownVTbl** iunknown = (IUnknownVTbl**)CFPlugInInstanceCreate(NULL, factoryID, kAudioServerPlugInTypeUUID);
    assert(iunknown != NULL);

    AudioServerPlugInDriverRef driver = NULL;
    HRESULT hr = (*iunknown)->QueryInterface(
        iunknown,
        CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID),
        (LPVOID*)&driver
    );
    assert(hr == S_OK && driver != NULL);
    (*iunknown)->Release(iunknown);

    assert((*driver)->Initialize(driver, &gStubHost) == noErr);

    // 1. Verify driver v2 version & custom property info list
    AudioObjectPropertyAddress verAddr = {
        kAudioCleanMicPropertyVersion,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    assert((*driver)->HasProperty(driver, kAudioObjectPlugInObject, 0, &verAddr));
    CFStringRef version = NULL;
    UInt32 size = sizeof(version);
    assert((*driver)->GetPropertyData(driver, kAudioObjectPlugInObject, 0, &verAddr, 0, NULL, sizeof(version), &size, &version) == noErr);
    assert(version != NULL && CFEqual(version, CFSTR("7")));

    AudioObjectPropertyAddress customAddr = {
        kAudioObjectPropertyCustomPropertyInfoList,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    UInt32 customSize = 0;
    assert((*driver)->GetPropertyDataSize(driver, kAudioObjectPlugInObject, 0, &customAddr, 0, NULL, &customSize) == noErr);
    assert(customSize == 6 * sizeof(AudioServerPlugInCustomPropertyInfo));

    // 2. Inactive by default: device list must be empty and UID lookup unknown
    AudioObjectPropertyAddress listAddr = {
        kAudioPlugInPropertyDeviceList,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    assert((*driver)->GetPropertyDataSize(driver, kAudioObjectPlugInObject, 0, &listAddr, 0, NULL, &size) == noErr);
    assert(size == 0);

    // 3. Activate virtual mic via 'cmac'
    AudioObjectPropertyAddress activeAddr = {
        kAudioCleanMicPropertyActive,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    Boolean settable = false;
    assert((*driver)->IsPropertySettable(driver, kAudioObjectPlugInObject, 0, &activeAddr, &settable) == noErr && settable);
    CFBooleanRef activeTrue = kCFBooleanTrue;
    assert((*driver)->SetPropertyData(driver, kAudioObjectPlugInObject, 1001, &activeAddr, 0, NULL, sizeof(activeTrue), &activeTrue) == noErr);

    assert((*driver)->GetPropertyDataSize(driver, kAudioObjectPlugInObject, 0, &listAddr, 0, NULL, &size) == noErr);
    assert(size == sizeof(AudioObjectID));
    AudioObjectID devID = 0;
    assert((*driver)->GetPropertyData(driver, kAudioObjectPlugInObject, 0, &listAddr, 0, NULL, size, &size, &devID) == noErr);
    assert(devID == 2);

    AudioObjectPropertyAddress nameAddr = {
        kAudioObjectPropertyName,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    CFStringRef name = NULL;
    assert((*driver)->GetPropertyData(driver, devID, 0, &nameAddr, 0, NULL, sizeof(name), &size, &name) == noErr);
    assert(CFEqual(name, CFSTR("fast-dpdfnet Clean Mic")));
    CFRelease(name);

    // 3b. Dynamic device name via 'cmnm' updates kAudioObjectPropertyName cleanly
    AudioObjectPropertyAddress dynNameAddr = {
        kAudioCleanMicPropertyDeviceName,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    CFStringRef customName = CFSTR("Clean Mic (MacBook Pro Microphone)");
    assert((*driver)->SetPropertyData(driver, kAudioObjectPlugInObject, 1001, &dynNameAddr, 0, NULL, sizeof(customName), &customName) == noErr);
    CFStringRef updatedName = NULL;
    assert((*driver)->GetPropertyData(driver, devID, 0, &nameAddr, 0, NULL, sizeof(updatedName), &size, &updatedName) == noErr);
    assert(updatedName != NULL && CFEqual(updatedName, customName));
    CFRelease(updatedName);

    // 3c. Verify input-only stream configuration (0 output streams prevents CoreAudio tap/ref issues)
    AudioObjectPropertyAddress outStreamsAddr = {
        kAudioDevicePropertyStreams,
        kAudioObjectPropertyScopeOutput,
        kAudioObjectPropertyElementMain,
    };
    UInt32 outStreamsSize = 99;
    assert((*driver)->GetPropertyDataSize(driver, devID, 0, &outStreamsAddr, 0, NULL, &outStreamsSize) == noErr);
    assert(outStreamsSize == 0);

    AudioObjectPropertyAddress inStreamsAddr = {
        kAudioDevicePropertyStreams,
        kAudioObjectPropertyScopeInput,
        kAudioObjectPropertyElementMain,
    };
    UInt32 inStreamsSize = 0;
    assert((*driver)->GetPropertyDataSize(driver, devID, 0, &inStreamsAddr, 0, NULL, &inStreamsSize) == noErr);
    assert(inStreamsSize == sizeof(AudioObjectID));

    AudioObjectPropertyAddress ztsAddr = {
        kAudioDevicePropertyZeroTimeStampPeriod,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    UInt32 zts = 0;
    assert((*driver)->GetPropertyData(driver, devID, 0, &ztsAddr, 0, NULL, sizeof(zts), &size, &zts) == noErr);
    assert(zts >= 10923);

    // 4. Register external reader (client 2), verify 'cmir' rises to 1
    AudioServerPlugInClientInfo readerInfo = {
        .mClientID = 2,
        .mProcessID = 2002,
        .mIsNativeEndian = true,
        .mBundleID = CFSTR("com.example.recorder"),
    };
    assert((*driver)->AddDeviceClient(driver, devID, &readerInfo) == noErr);
    Boolean willDo = false, inPlace = false;
    assert((*driver)->WillDoIOOperation(driver, devID, 2, kAudioServerPlugInIOOperationReadInput, &willDo, &inPlace) == noErr);
    assert(willDo && inPlace);
    assert((*driver)->WillDoIOOperation(driver, devID, 2, kAudioServerPlugInIOOperationWriteMix, &willDo, &inPlace) == noErr);
    assert(!willDo);
    assert((*driver)->StartIO(driver, devID, 2) == noErr);
    assert(readReaderCount(driver) == 1);

    // 6. Test direct PCM push via 'cmpa' -> ReadInput
    Float32 writeBuf[512];
    Float32 readBuf[512];
    for (int i = 0; i < 512; i++) {
        writeBuf[i] = sinf(2.0f * (float)M_PI * 440.0f * i / 48000.0f);
    }
    AudioObjectPropertyAddress pushAddr = {
        kAudioCleanMicPropertyPushAudio,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    CFDataRef pcmData = CFDataCreate(kCFAllocatorDefault, (const UInt8*)writeBuf, sizeof(writeBuf));
    assert(pcmData != NULL);
    assert((*driver)->SetPropertyData(driver, kAudioObjectPlugInObject, 1001, &pushAddr, 0, NULL, sizeof(pcmData), &pcmData) == noErr);
    CFRelease(pcmData);

    AudioServerPlugInIOCycleInfo cycle;
    memset(&cycle, 0, sizeof(cycle));
    cycle.mIOCycleCounter = 1;
    cycle.mNominalIOBufferFrameSize = 512;
    cycle.mInputTime.mSampleTime = 1024;

    assert((*driver)->DoIOOperation(driver, devID, 3, 2, kAudioServerPlugInIOOperationReadInput, 512, &cycle, readBuf, NULL) == noErr);
    for (int i = 0; i < 512; i++) {
        assert(fabsf(writeBuf[i] - readBuf[i]) < 1e-6f);
    }

    // 7. Sticky-client test: stopping ReadInput must still expire 'cmir' back to 0 within 1.65s.
    usleep(1650000);
    assert(readReaderCount(driver) == 0);

    // 7b. Resuming ReadInput wakes 'cmir' back to 1 immediately, and StopIO returns it to 0
    assert((*driver)->DoIOOperation(driver, devID, 3, 2, kAudioServerPlugInIOOperationReadInput, 512, &cycle, readBuf, NULL) == noErr);
    assert(readReaderCount(driver) == 1);
    assert((*driver)->StopIO(driver, devID, 2) == noErr);
    assert((*driver)->RemoveDeviceClient(driver, devID, &readerInfo) == noErr);
    assert(readReaderCount(driver) == 0);

    // 8. Deactivate device -> device vanishes from list
    CFBooleanRef activeFalse = kCFBooleanFalse;
    assert((*driver)->SetPropertyData(driver, kAudioObjectPlugInObject, 1001, &activeAddr, 0, NULL, sizeof(activeFalse), &activeFalse) == noErr);
    assert((*driver)->GetPropertyDataSize(driver, kAudioObjectPlugInObject, 0, &listAddr, 0, NULL, &size) == noErr);
    assert(size == 0);

    // Flush main dispatch queue so async notifications finish cleanly before Release
    usleep(20000);
    assert(gDeviceListNotifyCount >= 1);

    (*driver)->Release(driver);
    CFRelease(factories);
    CFRelease(plugin);
    printf("AutomationsCleanMic v2 driver harness passed!\n");
    return 0;
}
