//! Safe, zero-codegen `Protobuf` wire codec for Google Play `FDFE` delivery responses.
//!
//! Decodes `ResponseWrapper` -> `Payload` -> `DeliveryResponse` -> `AndroidAppDeliveryData`
//! including base APKs, Split-APK slices (`config.x86_64`, `config.arm64_v8a`, DPI/lang splits),
//! and `OBB` expansion files without introducing `unsafe` code or external `.proto` compilers.

use cosmodroid_core::AndroidAbi;

use crate::StoreError;

/// Protobuf wire types defined by the Protocol Buffers binary encoding specification.
const WIRE_VARINT: u32 = 0;
const WIRE_FIXED64: u32 = 1;
const WIRE_LEN_DELIMITED: u32 = 2;
const WIRE_FIXED32: u32 = 5;

/// Parsed raw field value from a `Protobuf` wire buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireValue<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

/// Zero-copy streaming reader over a `Protobuf` binary message.
#[derive(Debug, Clone)]
pub struct WireReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    /// Creates a reader positioned at the start of `buf`.
    pub const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// Reads the next `(field_number, WireValue)` pair, or `Ok(None)` at EOF.
    pub fn next_field(&mut self) -> Result<Option<(u32, WireValue<'a>)>, StoreError> {
        if self.pos >= self.buf.len() {
            return Ok(None);
        }
        let tag = self.read_varint()?;
        let field_number = u32::try_from(tag >> 3)
            .map_err(|_| StoreError::Protocol("protobuf field number overflow".into()))?;
        if field_number == 0 {
            return Err(StoreError::Protocol(
                "invalid protobuf field number 0".into(),
            ));
        }
        let wire_type = u32::try_from(tag & 0x07).unwrap_or(u32::MAX);

        let value = match wire_type {
            WIRE_VARINT => WireValue::Varint(self.read_varint()?),
            WIRE_FIXED64 => {
                let bytes = self.take_bytes(8)?;
                let mut arr = [0u8; 8];
                arr.copy_from_slice(bytes);
                WireValue::Fixed64(u64::from_le_bytes(arr))
            }
            WIRE_LEN_DELIMITED => {
                let len = usize::try_from(self.read_varint()?)
                    .map_err(|_| StoreError::Protocol("protobuf length overflow".into()))?;
                WireValue::Bytes(self.take_bytes(len)?)
            }
            WIRE_FIXED32 => {
                let bytes = self.take_bytes(4)?;
                let mut arr = [0u8; 4];
                arr.copy_from_slice(bytes);
                WireValue::Fixed32(u32::from_le_bytes(arr))
            }
            other => {
                return Err(StoreError::Protocol(format!(
                    "unsupported protobuf wire type {other}"
                )));
            }
        };

        Ok(Some((field_number, value)))
    }

    fn read_varint(&mut self) -> Result<u64, StoreError> {
        let mut result = 0u64;
        let mut shift = 0u32;

        loop {
            let byte = *self
                .buf
                .get(self.pos)
                .ok_or_else(|| StoreError::Protocol("unexpected EOF in protobuf varint".into()))?;
            self.pos += 1;

            if shift >= 64 {
                return Err(StoreError::Protocol(
                    "protobuf varint exceeds 64 bits".into(),
                ));
            }
            result |= u64::from(byte & 0x7f) << shift;
            if (byte & 0x80) == 0 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn take_bytes(&mut self, len: usize) -> Result<&'a [u8], StoreError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| StoreError::Protocol("protobuf slice offset overflow".into()))?;
        if end > self.buf.len() {
            return Err(StoreError::Protocol(
                "unexpected EOF in protobuf length-delimited field".into(),
            ));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
}

/// Minimal `Protobuf` binary encoder used for `FDFE` payloads and test fixtures.
#[derive(Debug, Default, Clone)]
pub struct WireWriter {
    buf: Vec<u8>,
}

impl WireWriter {
    /// Creates an empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Encodes a varint field (`wire_type = 0`).
    pub fn write_varint(&mut self, field_number: u32, value: u64) {
        let tag = (u64::from(field_number) << 3) | u64::from(WIRE_VARINT);
        self.push_varint(tag);
        self.push_varint(value);
    }

    /// Encodes a UTF-8 string field (`wire_type = 2`).
    pub fn write_string(&mut self, field_number: u32, value: &str) {
        self.write_bytes(field_number, value.as_bytes());
    }

    /// Encodes a length-delimited byte slice or nested message (`wire_type = 2`).
    pub fn write_bytes(&mut self, field_number: u32, bytes: &[u8]) {
        let tag = (u64::from(field_number) << 3) | u64::from(WIRE_LEN_DELIMITED);
        self.push_varint(tag);
        self.push_varint(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        self.buf.extend_from_slice(bytes);
    }

    /// Consumes the writer and returns the encoded bytes.
    pub fn finish(self) -> Vec<u8> {
        self.buf
    }

    fn push_varint(&mut self, mut value: u64) {
        loop {
            let mut byte = u8::try_from(value & 0x7f).unwrap_or(0);
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            self.buf.push(byte);
            if value == 0 {
                break;
            }
        }
    }
}

/// Decoded Split-APK slice from `AndroidAppDeliveryData.split_delivery_data` (field 15).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitDeliveryEntry {
    pub name: String,
    pub download_url: String,
    pub download_size: u64,
    pub sha256: Option<String>,
}

/// Decoded `OBB` expansion file from `AndroidAppDeliveryData.additional_file` (field 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpansionFileEntry {
    /// `0` = `main`, `1` = `patch`.
    pub file_type: u32,
    pub version_code: i64,
    pub size: u64,
    pub download_url: String,
}

/// Decoded Google Play `AndroidAppDeliveryData` containing base APK, splits, and `OBB`s.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedDeliveryData {
    pub download_size: u64,
    pub download_url: String,
    pub sha256: Option<String>,
    pub splits: Vec<SplitDeliveryEntry>,
    pub expansion_files: Vec<ExpansionFileEntry>,
}

/// Extracts an [`AndroidAbi`] if a Play Split-APK name targets a specific CPU architecture.
pub fn abi_from_split_name(split_name: &str) -> Option<AndroidAbi> {
    let lower = split_name.to_ascii_lowercase();
    if lower.contains("x86_64") || lower.contains("x86-64") {
        Some(AndroidAbi::X86_64)
    } else if lower.contains("arm64_v8a") || lower.contains("arm64-v8a") {
        Some(AndroidAbi::Arm64V8a)
    } else if lower.contains("armeabi_v7a") || lower.contains("armeabi-v7a") {
        Some(AndroidAbi::ArmeabiV7a)
    } else if std::path::Path::new(&lower)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("x86"))
        || lower.ends_with("_x86")
        || lower.ends_with("-x86")
        || lower == "x86"
    {
        Some(AndroidAbi::X86)
    } else {
        None
    }
}

/// Decodes a Google Play `FDFE` `ResponseWrapper` (or raw `AndroidAppDeliveryData`) payload.
pub fn decode_delivery_response(bytes: &[u8]) -> Result<ParsedDeliveryData, StoreError> {
    let mut reader = WireReader::new(bytes);
    while let Some((field, value)) = reader.next_field()? {
        if field == 1
            && let WireValue::Bytes(payload_bytes) = value
            && let Some(delivery) = decode_payload_for_delivery(payload_bytes)?
        {
            return Ok(delivery);
        }
    }

    // Fallback: allow callers/tests to pass raw `AndroidAppDeliveryData` directly.
    let direct = decode_app_delivery_data(bytes)?;
    if !direct.download_url.is_empty() {
        return Ok(direct);
    }

    Err(StoreError::Protocol(
        "Google Play FDFE response did not contain AndroidAppDeliveryData".into(),
    ))
}

fn decode_payload_for_delivery(bytes: &[u8]) -> Result<Option<ParsedDeliveryData>, StoreError> {
    let mut reader = WireReader::new(bytes);
    while let Some((field, value)) = reader.next_field()? {
        match (field, value) {
            // Payload.delivery_response (field 21) -> DeliveryResponse.app_delivery_data (field 2)
            (21, WireValue::Bytes(delivery_resp)) => {
                let mut inner = WireReader::new(delivery_resp);
                while let Some((f, v)) = inner.next_field()? {
                    if f == 2
                        && let WireValue::Bytes(data_bytes) = v
                    {
                        return Ok(Some(decode_app_delivery_data(data_bytes)?));
                    }
                }
            }
            // Payload.buy_response (field 4) -> PurchaseStatusResponse (field 1) -> app_delivery_data (field 2)
            (4, WireValue::Bytes(buy_resp)) => {
                if let Some(found) = decode_buy_response_delivery(buy_resp)? {
                    return Ok(Some(found));
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

fn decode_buy_response_delivery(bytes: &[u8]) -> Result<Option<ParsedDeliveryData>, StoreError> {
    let mut reader = WireReader::new(bytes);
    while let Some((field, value)) = reader.next_field()? {
        if field == 1
            && let WireValue::Bytes(status_bytes) = value
        {
            let mut inner = WireReader::new(status_bytes);
            while let Some((f, v)) = inner.next_field()? {
                if f == 2
                    && let WireValue::Bytes(data_bytes) = v
                {
                    return Ok(Some(decode_app_delivery_data(data_bytes)?));
                }
            }
        }
    }
    Ok(None)
}

/// Decodes a `Protobuf` `AndroidAppDeliveryData` message.
pub fn decode_app_delivery_data(bytes: &[u8]) -> Result<ParsedDeliveryData, StoreError> {
    let mut data = ParsedDeliveryData::default();
    let mut reader = WireReader::new(bytes);

    while let Some((field, value)) = reader.next_field()? {
        match (field, value) {
            (1, WireValue::Varint(size)) => data.download_size = size,
            (3, WireValue::Bytes(raw)) => data.download_url = decode_utf8(raw)?,
            (4, WireValue::Bytes(raw)) => data.expansion_files.push(decode_expansion_file(raw)?),
            (15, WireValue::Bytes(raw)) => data.splits.push(decode_split_entry(raw)?),
            (16, WireValue::Bytes(raw)) => {
                let s = decode_utf8(raw)?;
                if !s.is_empty() {
                    data.sha256 = Some(s);
                }
            }
            _ => {}
        }
    }

    Ok(data)
}

fn decode_split_entry(bytes: &[u8]) -> Result<SplitDeliveryEntry, StoreError> {
    let mut name = String::new();
    let mut download_url = String::new();
    let mut download_size = 0u64;
    let mut sha256 = None;

    let mut reader = WireReader::new(bytes);
    while let Some((field, value)) = reader.next_field()? {
        match (field, value) {
            (1, WireValue::Bytes(raw)) => name = decode_utf8(raw)?,
            (2, WireValue::Varint(size)) => download_size = size,
            (5, WireValue::Bytes(raw)) => download_url = decode_utf8(raw)?,
            (8, WireValue::Bytes(raw)) => {
                let s = decode_utf8(raw)?;
                if !s.is_empty() {
                    sha256 = Some(s);
                }
            }
            _ => {}
        }
    }

    Ok(SplitDeliveryEntry {
        name,
        download_url,
        download_size,
        sha256,
    })
}

fn decode_expansion_file(bytes: &[u8]) -> Result<ExpansionFileEntry, StoreError> {
    let mut file_type = 0u32;
    let mut version_code = 0i64;
    let mut size = 0u64;
    let mut download_url = String::new();

    let mut reader = WireReader::new(bytes);
    while let Some((field, value)) = reader.next_field()? {
        match (field, value) {
            (1, WireValue::Varint(ft)) => file_type = u32::try_from(ft).unwrap_or(0),
            (2, WireValue::Varint(vc)) => version_code = i64::try_from(vc).unwrap_or(0),
            (3, WireValue::Varint(sz)) => size = sz,
            (4, WireValue::Bytes(raw)) => download_url = decode_utf8(raw)?,
            _ => {}
        }
    }

    Ok(ExpansionFileEntry {
        file_type,
        version_code,
        size,
        download_url,
    })
}

/// Encodes [`ParsedDeliveryData`] inside a standard `ResponseWrapper` -> `Payload` -> `DeliveryResponse`.
pub fn encode_delivery_response_wrapper(data: &ParsedDeliveryData) -> Vec<u8> {
    let mut app_data = WireWriter::new();
    app_data.write_varint(1, data.download_size);
    app_data.write_string(3, &data.download_url);
    for obb in &data.expansion_files {
        let mut ew = WireWriter::new();
        ew.write_varint(1, u64::from(obb.file_type));
        ew.write_varint(2, u64::try_from(obb.version_code.max(0)).unwrap_or(0));
        ew.write_varint(3, obb.size);
        ew.write_string(4, &obb.download_url);
        app_data.write_bytes(4, &ew.finish());
    }
    for split in &data.splits {
        let mut sw = WireWriter::new();
        sw.write_string(1, &split.name);
        sw.write_varint(2, split.download_size);
        sw.write_string(5, &split.download_url);
        if let Some(sha) = &split.sha256 {
            sw.write_string(8, sha);
        }
        app_data.write_bytes(15, &sw.finish());
    }
    if let Some(sha) = &data.sha256 {
        app_data.write_string(16, sha);
    }

    let mut delivery_resp = WireWriter::new();
    delivery_resp.write_varint(1, 1); // status = OK
    delivery_resp.write_bytes(2, &app_data.finish());

    let mut payload = WireWriter::new();
    payload.write_bytes(21, &delivery_resp.finish());

    let mut wrapper = WireWriter::new();
    wrapper.write_bytes(1, &payload.finish());
    wrapper.finish()
}

fn decode_utf8(raw: &[u8]) -> Result<String, StoreError> {
    String::from_utf8(raw.to_vec())
        .map_err(|err| StoreError::Protocol(format!("invalid UTF-8 in protobuf string: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_fdfe_delivery_response_with_splits_and_obb() {
        let original = ParsedDeliveryData {
            download_size: 42_000_000,
            download_url: "https://cdn.example.invalid/base.apk".into(),
            sha256: Some("abc123".into()),
            splits: vec![
                SplitDeliveryEntry {
                    name: "config.x86_64".into(),
                    download_url: "https://cdn.example.invalid/split_x86_64.apk".into(),
                    download_size: 12_500_000,
                    sha256: Some("def456".into()),
                },
                SplitDeliveryEntry {
                    name: "config.xxhdpi".into(),
                    download_url: "https://cdn.example.invalid/split_xxhdpi.apk".into(),
                    download_size: 4_000_000,
                    sha256: None,
                },
            ],
            expansion_files: vec![ExpansionFileEntry {
                file_type: 0,
                version_code: 4201,
                size: 512_000_000,
                download_url: "https://cdn.example.invalid/main.4201.obb".into(),
            }],
        };

        let wire = encode_delivery_response_wrapper(&original);
        let decoded = decode_delivery_response(&wire).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn detects_abi_from_split_names() {
        assert_eq!(
            abi_from_split_name("config.x86_64"),
            Some(AndroidAbi::X86_64)
        );
        assert_eq!(
            abi_from_split_name("config.arm64_v8a"),
            Some(AndroidAbi::Arm64V8a)
        );
        assert_eq!(
            abi_from_split_name("config.armeabi_v7a"),
            Some(AndroidAbi::ArmeabiV7a)
        );
        assert_eq!(abi_from_split_name("config.x86"), Some(AndroidAbi::X86));
        assert_eq!(abi_from_split_name("config.xxhdpi"), None);
        assert_eq!(abi_from_split_name("config.en"), None);
    }
}
