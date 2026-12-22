//! Takes metadata (EXIF with GPS, XMP, comments, text, hidden extra pictures) out of JPEG, PNG and WebP files.
//! The picture itself is copied untouched.

#[derive(Debug, PartialEq, Eq)]
pub struct Cleaned {
    pub bytes: Vec<u8>,
    /// How many things were taken out. 0: the file was clean.
    pub removed: u32,
}

/// Nothing if it isn't one of these formats or is too damaged to be sure.
pub fn clean(b: &[u8]) -> Option<Cleaned> {
    match b {
        [0xff, 0xd8, ..] => jpeg(b),
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => png(b),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => webp(b),
        _ => None,
    }
}

/// The rotation in an EXIF segment, 1 if there is none
fn rotation(app1: &[u8]) -> u8 {
    let read = || {
        let t = app1.strip_prefix(b"Exif\0")?.get(1..)?;
        let little = t.first()? == &b'I';
        let int = |at: usize, n: usize| {
            let part = t.get(at..at.checked_add(n)?)?;
            let add = |sum: usize, b: &u8| sum << 8 | usize::from(*b);
            Some(if little { part.iter().rev().fold(0, add) } else { part.iter().fold(0, add) })
        };
        let dir = int(4, 4)?;
        let entries = (0..int(dir, 2)?).map(|i| dir + 2 + i * 12);
        let at = entries.take_while(|e| e + 12 <= t.len()).find(|e| int(*e, 2) == Some(0x112))?;
        int(at + 8, 2)
    };
    read().filter(|r| (2..=8).contains(r)).map_or(1, |r| r as u8)
}
/// An EXIF segment that says how the photo is turned and nothing else
fn only_rotation(r: u8) -> [u8; 36] {
    let mut s = *b"\xff\xe1\0\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\0\0\0\0\0\0\0\0";
    s[28] = r;
    s
}

fn jpeg(b: &[u8]) -> Option<Cleaned> {
    let mut out = b[..2].to_vec();
    let (mut i, mut removed, mut turned) = (2, 0, 1);
    while i + 2 <= b.len() {
        if b[i] != 0xff {
            return None;
        }
        let marker = b[i + 1];
        match marker {
            0xff => {
                i += 1; // filler
                continue;
            }
            0xd9 => {
                // the photo ends here; phones hide a second picture or a short video (with location) behind it
                out.extend(&b[i..i + 2]);
                removed += u32::from(b.len() > i + 2);
                break;
            }
            0xd0..=0xd7 | 0x01 => {
                out.extend(&b[i..i + 2]);
                i += 2;
                continue;
            }
            _ => {}
        }
        let end = i + 2 + usize::from(u16::from_be_bytes([*b.get(i + 2)?, *b.get(i + 3)?]));
        if end < i + 4 || end > b.len() {
            return None;
        }
        let (part, inside) = (&b[i..end], &b[i + 4..end]);
        let drop = match marker {
            0xe1 => {
                turned = turned.max(rotation(inside));
                part != only_rotation(turned)
            }
            0xe2 => inside.starts_with(b"MPF"), // index of the hidden pictures; other APP2 is the colour profile
            0xee => false,                      // Adobe colour info
            0xe3..=0xef | 0xfe => true,
            _ => false,
        };
        if drop {
            removed += 1;
        } else if marker != 0xe1 {
            out.extend(part);
        }
        i = end;
        if marker == 0xda {
            // picture data runs until the next real marker (FF00 = data, FFD0–D7 = restart points)
            let next = b[i..].windows(2).position(|w| w[0] == 0xff && !matches!(w[1], 0 | 0xff | 0xd0..=0xd7));
            let stop = next.map_or(b.len(), |n| i + n);
            out.extend(&b[i..stop]);
            i = stop;
        }
    }
    if turned > 1 {
        // or the photo would end up sideways. EXIF belongs right behind the start mark.
        out.splice(2..2, only_rotation(turned));
    }
    Some(Cleaned { bytes: out, removed })
}

fn png(b: &[u8]) -> Option<Cleaned> {
    let mut out = b[..8].to_vec();
    let (mut i, mut removed) = (8, 0);
    while i < b.len() {
        let len = u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?);
        let kind = b.get(i + 4..i + 8)?;
        let end = i.checked_add(12)?.checked_add(usize::try_from(len).ok()?)?;
        let part = b.get(i..end)?;
        // caBX: signed history of the picture
        if matches!(kind, b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME" | b"caBX") {
            removed += 1;
        } else {
            out.extend(part);
        }
        i = end;
        if kind == b"IEND" {
            // badly cropped screenshots keep the rest of the old picture behind the end
            removed += u32::from(i < b.len());
            break;
        }
    }
    Some(Cleaned { bytes: out, removed })
}

fn webp(b: &[u8]) -> Option<Cleaned> {
    let size = |at: usize| usize::try_from(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)).ok();
    let whole = size(4)?.checked_add(8)?.min(b.len());
    let mut out = b[..12].to_vec();
    let (mut i, mut removed) = (12, u32::from(whole < b.len()));
    while i + 8 <= whole {
        let len = size(i + 4)?;
        let end = i.checked_add(8)?.checked_add(len)?.checked_add(len & 1)?;
        let part = b.get(i..end)?;
        match &part[..4] {
            b"EXIF" | b"XMP " | b"C2PA" => removed += 1,
            _ => {
                let at = out.len();
                out.extend(part);
                if part.starts_with(b"VP8X") && len > 0 {
                    out[at + 8] &= !(0x08 | 0x04); // "has EXIF" and "has XMP"
                }
            }
        }
        i = end;
    }
    let size = u32::try_from(out.len() - 8).ok()?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some(Cleaned { bytes: out, removed })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn part(marker: u8, inside: &[u8]) -> Vec<u8> {
        [&[0xff, marker][..], &(inside.len() as u16 + 2).to_be_bytes(), inside].concat()
    }
    fn exif(turn: u8, big: bool) -> Vec<u8> {
        let mut e = if big { b"Exif\0\0MM\0*\0\0\0\x08\0\x02\0\x01\0\x02\0\0\0\x01GPS!\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0".to_vec() } else { only_rotation(turn)[4..].to_vec() };
        if big { e[37] = turn }
        e.extend(b"SECRET");
        e
    }
    const SCAN: &[u8] = b"\x01\x02\xff\0\x03\xff\xd0\x04\xff\xff";
    fn photo(app: &[Vec<u8>], tail: &[u8]) -> Vec<u8> {
        [b"\xff\xd8".to_vec(), part(0xe0, b"JFIF\0"), app.concat(), part(0xda, b"hdr"), SCAN[..8].to_vec(), b"\xff\xd9".to_vec(), tail.to_vec()].concat()
    }
    #[test]
    fn jpegs() {
        let bare = photo(&[], b"");
        assert_eq!(clean(&bare).unwrap(), Cleaned { bytes: bare.clone(), removed: 0 });
        let icc = part(0xe2, b"ICC_PROFILE");
        let dirty = photo(&[part(0xe1, &exif(1, false)), part(0xe2, b"MPF\0"), icc.clone(), part(0xfe, b"SECRET"), part(0xed, b"SECRET")], b"\xff\xd8SECRET");
        assert_eq!(clean(&dirty).unwrap(), Cleaned { bytes: photo(&[icc], b""), removed: 5 });
    }
    #[test]
    fn stays_turned() {
        for big in [false, true] {
            let once = clean(&photo(&[part(0xe1, &exif(6, big))], b"")).unwrap();
            assert_eq!((once.removed, &once.bytes[2..38]), (1, &only_rotation(6)[..]));
            assert!(!once.bytes.windows(6).any(|w| w == b"SECRET"));
            // and there is nothing left to do the second time
            assert_eq!(clean(&once.bytes).unwrap(), Cleaned { bytes: once.bytes.clone(), removed: 0 });
        }
    }
    #[test]
    fn png_leftovers() {
        let chunk = |k: &[u8], d: &[u8]| [&(d.len() as u32).to_be_bytes()[..], k, d, b"crc!"].concat();
        let sig = b"\x89PNG\r\n\x1a\n".to_vec();
        let good = [sig.clone(), chunk(b"IHDR", b"x"), chunk(b"IEND", b"")].concat();
        let dirty = [sig, chunk(b"IHDR", b"x"), chunk(b"tEXt", b"SECRET"), chunk(b"IEND", b""), b"SECRET".to_vec()].concat();
        assert_eq!(clean(&dirty).unwrap(), Cleaned { bytes: good.clone(), removed: 2 });
        assert_eq!(clean(&good).unwrap().removed, 0);
    }
    #[test]
    fn webps() {
        let file = |flags: u8, extra: &[u8]| {
            let body = [&b"WEBPVP8X\x02\0\0\0"[..], &[flags, 0], b"VP8 \x01\0\0\0a\0", extra].concat();
            [&b"RIFF"[..], &(body.len() as u32).to_le_bytes(), &body].concat()
        };
        let dirty = [file(0x1c, b"EXIF\x05\0\0\0GPS!!\0"), b"SECRET".to_vec()].concat();
        assert_eq!(clean(&dirty).unwrap(), Cleaned { bytes: file(0x10, b""), removed: 2 });
    }
    #[test]
    fn damaged_files_never_crash() {
        let all = [photo(&[part(0xe1, &exif(6, true))], b"x"), b"\x89PNG\r\n\x1a\n\0\0\0\x01IHDRxcrc!\0\0\0\0IENDcrc!".to_vec(), b"RIFF\x20\0\0\0WEBPVP8X\x02\0\0\0\0\0EXIF\x05\0\0\0GPS!!\0".to_vec()];
        for file in all {
            for n in 0..file.len() {
                clean(&file[..n]);
                for v in [0, 1, 0x7f, 0xff] {
                    let mut f = file.clone();
                    f[n] = v;
                    clean(&f);
                }
            }
        }
        clean(&[]);
    }
}
