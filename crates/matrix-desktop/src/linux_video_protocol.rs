//! Linux video helper wire responses. Framing does not establish protocol order.
use std::io::Read;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoError { Unavailable, UnsupportedCodec, InvalidMedia, Timeout, BackendFault, Cancelled }

#[derive(Debug, PartialEq, Eq)]
pub enum Response {
    Available,
    Ready(u64),
    Frame { pts_ms: u64, width: u32, height: u32, rgba: Vec<u8> },
    Ended,
    Error(VideoError),
}

pub fn read_response(input: &mut impl Read) -> Result<Response, VideoError> {
    let mut header = [0; 5];
    input.read_exact(&mut header).map_err(|_| VideoError::BackendFault)?;
    let len = u32::from_le_bytes(header[1..5].try_into().unwrap()) as usize;
    match (header[0], len) {
        (1, 2) => {
            let mut v = [0; 2];
            input.read_exact(&mut v).map_err(|_| VideoError::BackendFault)?;
            if u16::from_le_bytes(v) == 1 { Ok(Response::Available) } else { Err(VideoError::Unavailable) }
        }
        (2, 8) => {
            let mut v = [0; 8];
            input.read_exact(&mut v).map_err(|_| VideoError::BackendFault)?;
            Ok(Response::Ready(u64::from_le_bytes(v)))
        }
        (3, 16..=67_108_880) => {
            let mut meta = [0; 16];
            input.read_exact(&mut meta).map_err(|_| VideoError::BackendFault)?;
            let pts_ms = u64::from_le_bytes(meta[..8].try_into().unwrap());
            let width = u32::from_le_bytes(meta[8..12].try_into().unwrap());
            let height = u32::from_le_bytes(meta[12..].try_into().unwrap());
            if !(1..=4096).contains(&width) || !(1..=4096).contains(&height)
                || (width as usize) * (height as usize) * 4 != len - 16 {
                return Err(VideoError::BackendFault);
            }
            let mut rgba = vec![0; len - 16];
            input.read_exact(&mut rgba).map_err(|_| VideoError::BackendFault)?;
            Ok(Response::Frame { pts_ms, width, height, rgba })
        }
        (4, 0) => Ok(Response::Ended),
        (5, 1) => {
            let mut code = [0];
            input.read_exact(&mut code).map_err(|_| VideoError::BackendFault)?;
            let error = match code[0] {
                1 => VideoError::Unavailable, 2 => VideoError::UnsupportedCodec,
                3 => VideoError::InvalidMedia, 4 => VideoError::Timeout,
                5 => VideoError::BackendFault, 6 => VideoError::Cancelled,
                _ => return Err(VideoError::BackendFault),
            };
            Ok(Response::Error(error))
        }
        _ => Err(VideoError::BackendFault),
    }
}
