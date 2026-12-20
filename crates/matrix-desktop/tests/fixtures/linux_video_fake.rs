// Deterministic synthetic helper for the private-pipe session tests.
use std::io::{Read, Write};
fn main() -> std::io::Result<()> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut hello = [0; 7];
    input.read_exact(&mut hello)?;
    if hello != [1, 2, 0, 0, 0, 1, 0] { return Err(std::io::ErrorKind::InvalidData.into()); }
    output.write_all(&[1, 2, 0, 0, 0, 1, 0])?;
    output.flush()?;
    let mut head = [0; 5];
    input.read_exact(&mut head)?;
    let len = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
    if len > 32 { std::thread::park(); return Ok(()); }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    match data.as_slice() {
        b"die" => return Ok(()),
        b"stall" => { input.read_exact(&mut [0])?; return Ok(()); },
        _ => {},
    }
    if head[0] == 3 {
        output.write_all(&[2, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])?;
        output.flush()?;
        input.read_exact(&mut head)?;
        if head != [4, 0, 0, 0, 0] { return Err(std::io::ErrorKind::InvalidData.into()); }
    }
    output.write_all(&[3, 20, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 9, 8, 7, 6])?;
    if head[0] == 4 { output.write_all(&[4, 0, 0, 0, 0])?; }
    Ok(())
}
