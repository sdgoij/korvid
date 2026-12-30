//! Minimal Mach-O adjustments for packaging a payload before macOS signing.
//!
//! Korvid's package format appends `[payload][footer]` after the runner
//! executable (ADR 007/017). macOS `codesign` strict validation rejects bytes
//! that sit outside the Mach-O segments, so before signing an appended output
//! we remove any linker-added code signature and fold the appended bytes into
//! `__LINKEDIT`. `codesign` then adds a fresh signature covering the payload.

use thiserror::Error;

const MH_MAGIC_64: u32 = 0xfeed_facf;
const LC_SEGMENT_64: u32 = 0x19;
const LC_CODE_SIGNATURE: u32 = 0x1d;
const HEADER_SIZE: usize = 32;
const LINKEDIT_PAGE: u64 = 0x4000;

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum MachoError {
    #[error("not a 64-bit Mach-O executable")]
    NotMachO64,
    #[error("Mach-O is truncated")]
    Truncated,
    #[error("Mach-O has no room for its load commands")]
    LoadCommands,
    #[error("Mach-O has no __LINKEDIT segment")]
    MissingLinkEdit,
    #[error("Mach-O __LINKEDIT does not end at the original file length")]
    LinkEditEnd,
    #[error("Mach-O code signature is not at the end of the original file")]
    CodeSignatureEnd,
    #[error("Mach-O has more than one LC_CODE_SIGNATURE")]
    DuplicateCodeSignature,
    #[error("appended payload length {0} exceeds the file size")]
    AppendedLength(usize),
}

struct LinkEdit {
    command: usize,
    fileoff: u64,
    filesize: u64,
    vmsize: u64,
}

struct CodeSignature {
    command: usize,
    size: usize,
    dataoff: u64,
    datasize: u64,
}

/// Move `appended_len` trailing bytes into `__LINKEDIT` and remove any old
/// `LC_CODE_SIGNATURE` command and data.
pub(crate) fn embed_appended_payload(mut bytes: Vec<u8>, appended_len: usize) -> Result<Vec<u8>, MachoError> {
    if appended_len == 0 {
        return Ok(bytes);
    }
    let original_len = bytes
        .len()
        .checked_sub(appended_len)
        .ok_or(MachoError::AppendedLength(appended_len))?;
    if original_len < HEADER_SIZE {
        return Err(MachoError::NotMachO64);
    }
    if read_u32(&bytes, 0)? != MH_MAGIC_64 {
        return Err(MachoError::NotMachO64);
    }
    let ncmds = read_u32(&bytes, 16)? as usize;
    let sizeofcmds = read_u32(&bytes, 20)? as usize;
    let commands_end = HEADER_SIZE.checked_add(sizeofcmds).ok_or(MachoError::Truncated)?;
    if commands_end > bytes.len() {
        return Err(MachoError::Truncated);
    }

    let mut linkedit = None;
    let mut signature = None;
    let mut offset = HEADER_SIZE;
    for _ in 0..ncmds {
        if offset.checked_add(8).is_none_or(|end| end > commands_end) {
            return Err(MachoError::LoadCommands);
        }
        let command = read_u32(&bytes, offset)?;
        let size = read_u32(&bytes, offset + 4)? as usize;
        if size < 8 || offset.checked_add(size).is_none_or(|end| end > commands_end) {
            return Err(MachoError::LoadCommands);
        }
        match command {
            LC_SEGMENT_64 => {
                if size < 72 {
                    return Err(MachoError::LoadCommands);
                }
                let name = &bytes[offset + 8..offset + 24];
                let name = name.split(|byte| *byte == 0).next().unwrap_or(name);
                if name == b"__LINKEDIT" {
                    if linkedit.is_some() {
                        return Err(MachoError::LoadCommands);
                    }
                    linkedit = Some(LinkEdit {
                        command: offset,
                        fileoff: read_u64(&bytes, offset + 40)?,
                        filesize: read_u64(&bytes, offset + 48)?,
                        vmsize: read_u64(&bytes, offset + 32)?,
                    });
                }
            }
            LC_CODE_SIGNATURE => {
                if size < 16 {
                    return Err(MachoError::LoadCommands);
                }
                if signature.is_some() {
                    return Err(MachoError::DuplicateCodeSignature);
                }
                signature = Some(CodeSignature {
                    command: offset,
                    size,
                    dataoff: read_u32(&bytes, offset + 8)? as u64,
                    datasize: read_u32(&bytes, offset + 12)? as u64,
                });
            }
            _ => {}
        }
        offset += size;
    }

    let linkedit = linkedit.ok_or(MachoError::MissingLinkEdit)?;
    let linkedit_end = linkedit
        .fileoff
        .checked_add(linkedit.filesize)
        .ok_or(MachoError::LinkEditEnd)?;
    if linkedit_end != original_len as u64 {
        return Err(MachoError::LinkEditEnd);
    }

    if let Some(signature) = &signature {
        if signature.dataoff < linkedit.fileoff
            || signature.dataoff.checked_add(signature.datasize) != Some(original_len as u64)
        {
            return Err(MachoError::CodeSignatureEnd);
        }
        let cut = usize::try_from(signature.dataoff).map_err(|_| MachoError::CodeSignatureEnd)?;
        bytes.drain(cut..original_len);
    }

    let new_filesize = (bytes.len() as u64)
        .checked_sub(linkedit.fileoff)
        .ok_or(MachoError::LinkEditEnd)?;
    write_u64(&mut bytes, linkedit.command + 48, new_filesize)?;
    let aligned = new_filesize.div_ceil(LINKEDIT_PAGE) * LINKEDIT_PAGE;
    let new_vmsize = linkedit.vmsize.max(aligned);
    write_u64(&mut bytes, linkedit.command + 32, new_vmsize)?;

    if let Some(signature) = signature {
        let commands_end = HEADER_SIZE + sizeofcmds;
        let command_end = signature.command + signature.size;
        bytes.copy_within(command_end..commands_end, signature.command);
        let new_sizeofcmds = sizeofcmds - signature.size;
        bytes[HEADER_SIZE + new_sizeofcmds..commands_end].fill(0);
        write_u32(&mut bytes, 16, (ncmds - 1) as u32)?;
        write_u32(&mut bytes, 20, new_sizeofcmds as u32)?;
    }

    Ok(bytes)
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, MachoError> {
    let slice = bytes.get(offset..offset + 4).ok_or(MachoError::Truncated)?;
    let array: [u8; 4] = slice.try_into().map_err(|_| MachoError::Truncated)?;
    Ok(u32::from_le_bytes(array))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, MachoError> {
    let slice = bytes.get(offset..offset + 8).ok_or(MachoError::Truncated)?;
    let array: [u8; 8] = slice.try_into().map_err(|_| MachoError::Truncated)?;
    Ok(u64::from_le_bytes(array))
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) -> Result<(), MachoError> {
    let slice = bytes.get_mut(offset..offset + 4).ok_or(MachoError::Truncated)?;
    slice.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn write_u64(bytes: &mut [u8], offset: usize, value: u64) -> Result<(), MachoError> {
    let slice = bytes.get_mut(offset..offset + 8).ok_or(MachoError::Truncated)?;
    slice.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINKEDIT_FILEOFF: usize = 1024;
    const LINKEDIT_FILESIZE: usize = 512;
    const SIGNATURE_OFFSET: usize = LINKEDIT_FILEOFF + LINKEDIT_FILESIZE - 64;
    const SIGNATURE_SIZE: u64 = 64;

    fn synthetic_macho(with_signature: bool, payload: &[u8]) -> Vec<u8> {
        let original_len = LINKEDIT_FILEOFF + LINKEDIT_FILESIZE;
        let commands = if with_signature { 72 + 16 } else { 72 };
        let mut bytes = vec![0u8; original_len];
        write_u32(&mut bytes, 0, MH_MAGIC_64).unwrap_or_else(|error| panic!("{error}"));
        write_u32(&mut bytes, 16, if with_signature { 2 } else { 1 }).unwrap_or_else(|error| panic!("{error}"));
        write_u32(&mut bytes, 20, commands as u32).unwrap_or_else(|error| panic!("{error}"));
        write_u32(&mut bytes, HEADER_SIZE, LC_SEGMENT_64).unwrap_or_else(|error| panic!("{error}"));
        write_u32(&mut bytes, HEADER_SIZE + 4, 72).unwrap_or_else(|error| panic!("{error}"));
        bytes[HEADER_SIZE + 8..HEADER_SIZE + 18].copy_from_slice(b"__LINKEDIT");
        write_u64(&mut bytes, HEADER_SIZE + 32, 0x4000).unwrap_or_else(|error| panic!("{error}"));
        write_u64(&mut bytes, HEADER_SIZE + 40, LINKEDIT_FILEOFF as u64).unwrap_or_else(|error| panic!("{error}"));
        write_u64(&mut bytes, HEADER_SIZE + 48, LINKEDIT_FILESIZE as u64).unwrap_or_else(|error| panic!("{error}"));
        if with_signature {
            let sig_command = HEADER_SIZE + 72;
            write_u32(&mut bytes, sig_command, LC_CODE_SIGNATURE).unwrap_or_else(|error| panic!("{error}"));
            write_u32(&mut bytes, sig_command + 4, 16).unwrap_or_else(|error| panic!("{error}"));
            write_u32(&mut bytes, sig_command + 8, SIGNATURE_OFFSET as u32).unwrap_or_else(|error| panic!("{error}"));
            write_u32(&mut bytes, sig_command + 12, SIGNATURE_SIZE as u32).unwrap_or_else(|error| panic!("{error}"));
        }
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn moves_appended_payload_into_linkedit_and_removes_the_old_signature() -> Result<(), String> {
        let payload = b"snapshot-payload";
        let unsigned = embed_appended_payload(synthetic_macho(false, payload), payload.len())
            .map_err(|error| error.to_string())?;
        assert_eq!(unsigned.len(), LINKEDIT_FILEOFF + LINKEDIT_FILESIZE + payload.len());
        assert_eq!(
            read_u64(&unsigned, HEADER_SIZE + 48).map_err(|error| error.to_string())?,
            (LINKEDIT_FILESIZE + payload.len()) as u64
        );
        assert_eq!(&unsigned[unsigned.len() - payload.len()..], payload);

        let signed =
            embed_appended_payload(synthetic_macho(true, payload), payload.len()).map_err(|error| error.to_string())?;
        assert_eq!(
            signed.len(),
            LINKEDIT_FILEOFF + LINKEDIT_FILESIZE - SIGNATURE_SIZE as usize + payload.len()
        );
        assert_eq!(read_u32(&signed, 16).map_err(|error| error.to_string())?, 1);
        assert_eq!(read_u32(&signed, 20).map_err(|error| error.to_string())?, 72);
        assert_eq!(
            read_u64(&signed, HEADER_SIZE + 48).map_err(|error| error.to_string())?,
            (LINKEDIT_FILESIZE - SIGNATURE_SIZE as usize + payload.len()) as u64
        );
        assert_eq!(&signed[signed.len() - payload.len()..], payload);
        Ok(())
    }

    #[test]
    fn rejects_malformed_macho_inputs() {
        let mut bad_magic = synthetic_macho(false, b"payload");
        write_u32(&mut bad_magic, 0, 0).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(embed_appended_payload(bad_magic, 7), Err(MachoError::NotMachO64));
        assert_eq!(embed_appended_payload(vec![0; 4], 1), Err(MachoError::NotMachO64));
        assert_eq!(
            embed_appended_payload(vec![0; 40], 100),
            Err(MachoError::AppendedLength(100))
        );
        let mut wrong_end = synthetic_macho(false, b"payload");
        write_u64(&mut wrong_end, HEADER_SIZE + 48, 100).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(embed_appended_payload(wrong_end, 7), Err(MachoError::LinkEditEnd));
        let mut missing = synthetic_macho(false, b"payload");
        missing[HEADER_SIZE + 8..HEADER_SIZE + 18].copy_from_slice(b"__NOTREAL_");
        assert_eq!(embed_appended_payload(missing, 7), Err(MachoError::MissingLinkEdit));
    }
}
