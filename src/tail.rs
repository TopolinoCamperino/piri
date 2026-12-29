//! Ciò che `pubblica` e PIRI devono intendere allo stesso modo: la chiave di lettura
//! in coda al programma e il testo che viene firmato.

const MARK: &[u8; 8] = b"PIRI-key";

/// La coda è: chiave, lunghezza (2 byte), MARK. Windows ignora i byte oltre la fine del programma.
pub fn read(end: &[u8]) -> Option<&str> {
    let (rest, len) = end.strip_suffix(MARK)?.split_last_chunk::<2>()?;
    let from = rest.len().checked_sub(u16::from_le_bytes(*len) as usize)?;
    std::str::from_utf8(&rest[from..]).ok().filter(|t| !t.is_empty())
}

#[allow(dead_code)] // usata da `pubblica`
pub fn add(program: &mut Vec<u8>, token: &str) {
    program.extend_from_slice(token.as_bytes());
    program.extend_from_slice(&(token.len() as u16).to_le_bytes());
    program.extend_from_slice(MARK);
}

/// "PIRI-update", la versione e il programma, separati da uno zero: una vecchia versione
/// non può essere ripresentata con un numero nuovo.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn message(version: &str, program: &[u8]) -> Vec<u8> {
    [b"PIRI-update\0", version.as_bytes(), b"\0", program].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_at_the_end_is_found() {
        let mut program = vec![0u8; 5000];
        assert_eq!(read(&program), None);
        add(&mut program, "github_pat_abc");
        assert_eq!(read(&program), Some("github_pat_abc"));
        assert_eq!(read(&program[program.len() - 1024..]), Some("github_pat_abc"));
        assert_eq!(read(b"\xff\xffPIRI-key"), None, "lunghezza falsa");
        assert_eq!(read(b"PIRI-key"), None);
    }
}
