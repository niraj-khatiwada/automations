//! Minimal zero-dependency ONNX ModelProto parser for FastDPDFNet `seq_bt_v1` models.
//!
//! Only extracts `metadata_props` and `graph.initializer` tensors (`FLOAT` and `INT8`),
//! avoiding protobuf codegen or `libonnxruntime` runtime dependencies.

use std::collections::HashMap;

#[derive(Debug, Clone)]
pub enum TensorData {
    Float(Vec<f32>),
    Int8(Vec<i8>),
}

#[derive(Debug, Clone)]
pub struct Tensor {
    pub dims: Vec<usize>,
    pub data: TensorData,
}

impl Tensor {
    pub fn as_f32(&self) -> Result<&[f32], String> {
        match &self.data {
            TensorData::Float(v) => Ok(v),
            TensorData::Int8(_) => Err("expected FLOAT tensor, got INT8".into()),
        }
    }

    pub fn as_i8(&self) -> Result<&[i8], String> {
        match &self.data {
            TensorData::Int8(v) => Ok(v),
            TensorData::Float(_) => Err("expected INT8 tensor, got FLOAT".into()),
        }
    }
}

pub struct ParsedOnnx {
    pub metadata: HashMap<String, String>,
    pub initializers: HashMap<String, Tensor>,
}

pub fn parse_onnx(bytes: &[u8]) -> Result<ParsedOnnx, String> {
    let mut metadata = HashMap::new();
    let mut initializers = HashMap::new();
    let mut pos = 0;

    while pos < bytes.len() {
        let (field, wire) = read_key(bytes, &mut pos)?;
        match (field, wire) {
            // ModelProto.graph (field 7, length-delimited)
            (7, 2) => {
                let slice = read_bytes(bytes, &mut pos)?;
                parse_graph(slice, &mut initializers)?;
            }
            // ModelProto.metadata_props (field 14, length-delimited)
            (14, 2) => {
                let slice = read_bytes(bytes, &mut pos)?;
                let (k, v) = parse_kv(slice)?;
                metadata.insert(k, v);
            }
            _ => skip_field(bytes, &mut pos, wire)?,
        }
    }

    Ok(ParsedOnnx {
        metadata,
        initializers,
    })
}

fn parse_graph(bytes: &[u8], initializers: &mut HashMap<String, Tensor>) -> Result<(), String> {
    let mut pos = 0;
    while pos < bytes.len() {
        let (field, wire) = read_key(bytes, &mut pos)?;
        match (field, wire) {
            // GraphProto.initializer (field 5, length-delimited)
            (5, 2) => {
                let slice = read_bytes(bytes, &mut pos)?;
                let (name, tensor) = parse_tensor(slice)?;
                if !name.is_empty() {
                    initializers.insert(name, tensor);
                }
            }
            _ => skip_field(bytes, &mut pos, wire)?,
        }
    }
    Ok(())
}

fn parse_kv(bytes: &[u8]) -> Result<(String, String), String> {
    let mut key = String::new();
    let mut val = String::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let (field, wire) = read_key(bytes, &mut pos)?;
        match (field, wire) {
            (1, 2) => {
                let s = read_bytes(bytes, &mut pos)?;
                key = std::str::from_utf8(s)
                    .map_err(|e| format!("invalid utf8 in metadata key: {e}"))?
                    .to_string();
            }
            (2, 2) => {
                let s = read_bytes(bytes, &mut pos)?;
                val = std::str::from_utf8(s)
                    .map_err(|e| format!("invalid utf8 in metadata value: {e}"))?
                    .to_string();
            }
            _ => skip_field(bytes, &mut pos, wire)?,
        }
    }
    Ok((key, val))
}

fn parse_tensor(bytes: &[u8]) -> Result<(String, Tensor), String> {
    let mut dims = Vec::new();
    let mut data_type: u64 = 0;
    let mut name = String::new();
    let mut raw_data: Option<&[u8]> = None;
    let mut float_data = Vec::new();
    let mut int32_data = Vec::new();
    let mut pos = 0;

    while pos < bytes.len() {
        let (field, wire) = read_key(bytes, &mut pos)?;
        match (field, wire) {
            // TensorProto.dims (field 1)
            (1, 0) => {
                let v = read_varint(bytes, &mut pos)?;
                dims.push(v as usize);
            }
            (1, 2) => {
                let packed = read_bytes(bytes, &mut pos)?;
                let mut p = 0;
                while p < packed.len() {
                    dims.push(read_varint(packed, &mut p)? as usize);
                }
            }
            // TensorProto.data_type (field 2)
            (2, 0) => {
                data_type = read_varint(bytes, &mut pos)?;
            }
            // TensorProto.float_data (field 4)
            (4, 5) => {
                let bits = read_fixed32(bytes, &mut pos)?;
                float_data.push(f32::from_le_bytes(bits));
            }
            (4, 2) => {
                let packed = read_bytes(bytes, &mut pos)?;
                for chunk in packed.chunks_exact(4) {
                    float_data.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
            }
            // TensorProto.int32_data (field 5)
            (5, 0) => {
                int32_data.push(read_varint(bytes, &mut pos)? as i32);
            }
            (5, 2) => {
                let packed = read_bytes(bytes, &mut pos)?;
                let mut p = 0;
                while p < packed.len() {
                    int32_data.push(read_varint(packed, &mut p)? as i32);
                }
            }
            // TensorProto.name (field 8)
            (8, 2) => {
                let s = read_bytes(bytes, &mut pos)?;
                name = std::str::from_utf8(s)
                    .map_err(|e| format!("invalid utf8 in tensor name: {e}"))?
                    .to_string();
            }
            // TensorProto.raw_data (field 9)
            (9, 2) => {
                raw_data = Some(read_bytes(bytes, &mut pos)?);
            }
            _ => skip_field(bytes, &mut pos, wire)?,
        }
    }

    let data = match data_type {
        // FLOAT = 1
        1 => {
            if let Some(raw) = raw_data {
                let mut out = Vec::with_capacity(raw.len() / 4);
                for chunk in raw.chunks_exact(4) {
                    out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
                TensorData::Float(out)
            } else {
                TensorData::Float(float_data)
            }
        }
        // INT8 = 3
        3 => {
            if let Some(raw) = raw_data {
                TensorData::Int8(raw.iter().map(|&b| b as i8).collect())
            } else {
                TensorData::Int8(int32_data.into_iter().map(|v| v as i8).collect())
            }
        }
        other => {
            return Err(format!("unsupported TensorProto data_type={other} on {name}"));
        }
    };

    Ok((name, Tensor { dims, data }))
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        if *pos >= bytes.len() {
            return Err("unexpected EOF reading varint".into());
        }
        let byte = bytes[*pos];
        *pos += 1;
        result |= ((byte & 0x7f) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err("varint overflow".into());
        }
    }
}

fn read_key(bytes: &[u8], pos: &mut usize) -> Result<(u32, u8), String> {
    let key = read_varint(bytes, pos)?;
    Ok(((key >> 3) as u32, (key & 0x07) as u8))
}

fn read_bytes<'a>(bytes: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
    let len = read_varint(bytes, pos)? as usize;
    let end = pos.checked_add(len).ok_or("length overflow")?;
    if end > bytes.len() {
        return Err("unexpected EOF reading length-delimited field".into());
    }
    let slice = &bytes[*pos..end];
    *pos = end;
    Ok(slice)
}

fn read_fixed32(bytes: &[u8], pos: &mut usize) -> Result<[u8; 4], String> {
    let end = pos.checked_add(4).ok_or("offset overflow")?;
    if end > bytes.len() {
        return Err("unexpected EOF reading fixed32".into());
    }
    let out = [bytes[*pos], bytes[*pos + 1], bytes[*pos + 2], bytes[*pos + 3]];
    *pos = end;
    Ok(out)
}

fn skip_field(bytes: &[u8], pos: &mut usize, wire: u8) -> Result<(), String> {
    match wire {
        0 => {
            read_varint(bytes, pos)?;
        }
        1 => {
            *pos = pos.checked_add(8).ok_or("offset overflow")?;
            if *pos > bytes.len() {
                return Err("unexpected EOF skipping fixed64".into());
            }
        }
        2 => {
            read_bytes(bytes, pos)?;
        }
        5 => {
            read_fixed32(bytes, pos)?;
        }
        other => return Err(format!("unsupported protobuf wire type {other}")),
    }
    Ok(())
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;

    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("invalid base64 byte: {b}")),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}
