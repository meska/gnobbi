#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use std::io::{Read, Write};
    let mut hello = [0; 7];
    std::io::stdin().read_exact(&mut hello)?;
    if hello != [1, 2, 0, 0, 0, 1, 0] {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    // The stub never claims availability or receives media.
    std::io::stdout().write_all(&[5, 1, 0, 0, 0, 1])
}

#[cfg(not(target_os = "linux"))]
fn main() {}
