#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8 { bom: bool },
    Utf16Le,
    Utf16Be,
    Bytes,
}

pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub invalid_utf8: bool,
}

pub fn decode(bytes: &[u8]) -> Result<Decoded, &'static str> {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let text = decode_utf16(&bytes[2..], true)?;
        return Ok(Decoded {
            text,
            encoding: Encoding::Utf16Le,
            invalid_utf8: false,
        });
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let text = decode_utf16(&bytes[2..], false)?;
        return Ok(Decoded {
            text,
            encoding: Encoding::Utf16Be,
            invalid_utf8: false,
        });
    }
    let (body, bom) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (&bytes[3..], true)
    } else {
        (bytes, false)
    };
    match std::str::from_utf8(body) {
        Ok(text) => Ok(Decoded {
            text: text.replace("\r\n", "\n"),
            encoding: Encoding::Utf8 { bom },
            invalid_utf8: false,
        }),
        Err(_) => Ok(Decoded {
            text: String::from_utf8_lossy(body).replace("\r\n", "\n"),
            encoding: Encoding::Bytes,
            invalid_utf8: true,
        }),
    }
}

fn decode_utf16(bytes: &[u8], le: bool) -> Result<String, &'static str> {
    if !bytes.len().is_multiple_of(2) {
        return Err("encoding");
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.as_chunks::<2>().0 {
        units.push(if le {
            u16::from_le_bytes([chunk[0], chunk[1]])
        } else {
            u16::from_be_bytes([chunk[0], chunk[1]])
        });
    }
    String::from_utf16(&units)
        .map(|s| s.replace("\r\n", "\n"))
        .map_err(|_| "encoding")
}

pub fn encode(text: &str, encoding: Encoding, newline: &str) -> Vec<u8> {
    let body = if newline == "\r\n" {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    };
    match encoding {
        Encoding::Utf8 { bom } => {
            let mut out = Vec::new();
            if bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(body.as_bytes());
            out
        }
        Encoding::Utf16Le => {
            let mut out = vec![0xFF, 0xFE];
            for unit in body.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        Encoding::Utf16Be => {
            let mut out = vec![0xFE, 0xFF];
            for unit in body.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            out
        }
        Encoding::Bytes => body.into_bytes(),
    }
}

pub fn first_newline(bytes: &[u8]) -> &'static str {
    if bytes.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}
