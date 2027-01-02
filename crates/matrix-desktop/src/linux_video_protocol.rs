//! Linux video helper wire responses. Framing does not establish protocol order.
use std::io::{Read, Write};

pub const MAX_VIDEO_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub enum Request<'a> {
    Hello,
    Poster(&'a [u8]),
    Open(&'a [u8]),
    Play,
    Pause,
    Seek(u64),
    Loop(bool),
    Close,
    Mute(bool),
    /// Percent of the file's own level (0..=100).
    Volume(u8),
    /// `Open` without the file's sound: a bubble, always muted, leaves the sound server alone.
    OpenPictures(&'a [u8]),
}

#[derive(Debug, PartialEq, Eq)]
pub enum OwnedRequest {
    Hello, Poster(Vec<u8>), Open(Vec<u8>), Play, Pause, Seek(u64), Loop(bool), Close, Mute(bool), OpenPictures(Vec<u8>), Volume(u8),
}

pub fn read_request(input: &mut impl Read) -> Result<OwnedRequest, VideoError> {
    let mut header = [0; 5];
    input.read_exact(&mut header).map_err(|_| VideoError::BackendFault)?;
    let len = u32::from_le_bytes(header[1..].try_into().unwrap()) as usize;
    match (header[0], len) {
        (1, 2) => {
            let mut version = [0; 2];
            input.read_exact(&mut version).map_err(|_| VideoError::BackendFault)?;
            if u16::from_le_bytes(version) == 1 { Ok(OwnedRequest::Hello) } else { Err(VideoError::Unavailable) }
        }
        (2 | 3 | 10, 0..=MAX_VIDEO_BYTES) => {
            let mut bytes = vec![0; len];
            input.read_exact(&mut bytes).map_err(|_| VideoError::BackendFault)?;
            Ok(match header[0] { 2 => OwnedRequest::Poster(bytes), 3 => OwnedRequest::Open(bytes), _ => OwnedRequest::OpenPictures(bytes) })
        }
        (4, 0) => Ok(OwnedRequest::Play), (5, 0) => Ok(OwnedRequest::Pause),
        (6, 8) => { let mut b = [0; 8]; input.read_exact(&mut b).map_err(|_| VideoError::BackendFault)?; Ok(OwnedRequest::Seek(u64::from_le_bytes(b))) },
        (7, 1) => { let mut b = [0]; input.read_exact(&mut b).map_err(|_| VideoError::BackendFault)?; match b[0] { 0 => Ok(OwnedRequest::Loop(false)), 1 => Ok(OwnedRequest::Loop(true)), _ => Err(VideoError::BackendFault) } },
        (8, 0) => Ok(OwnedRequest::Close),
        (9, 1) => { let mut b = [0]; input.read_exact(&mut b).map_err(|_| VideoError::BackendFault)?; match b[0] { 0 => Ok(OwnedRequest::Mute(false)), 1 => Ok(OwnedRequest::Mute(true)), _ => Err(VideoError::BackendFault) } },
        (11, 1) => { let mut b = [0]; input.read_exact(&mut b).map_err(|_| VideoError::BackendFault)?; if b[0] <= 100 { Ok(OwnedRequest::Volume(b[0])) } else { Err(VideoError::BackendFault) } },
        (2 | 3 | 10, _) => Err(VideoError::InvalidMedia),
        _ => Err(VideoError::BackendFault),
    }
}

pub fn write_request(output: &mut impl Write, request: Request<'_>) -> Result<(), VideoError> {
    let (tag, len) = match &request {
        Request::Hello => (1, 2),
        Request::Poster(b) | Request::Open(b) | Request::OpenPictures(b) if b.len() > MAX_VIDEO_BYTES => return Err(VideoError::InvalidMedia),
        Request::Poster(b) => (2, b.len()),
        Request::Open(b) => (3, b.len()),
        Request::OpenPictures(b) => (10, b.len()),
        Request::Play => (4, 0), Request::Pause => (5, 0), Request::Seek(_) => (6, 8),
        Request::Loop(_) => (7, 1), Request::Close => (8, 0), Request::Mute(_) => (9, 1), Request::Volume(_) => (11, 1),
    };
    let mut header = [0; 5];
    header[0] = tag;
    header[1..].copy_from_slice(&(len as u32).to_le_bytes());
    let result = output.write_all(&header).and_then(|_| match request {
        Request::Hello => output.write_all(&1u16.to_le_bytes()),
        Request::Poster(bytes) | Request::Open(bytes) | Request::OpenPictures(bytes) => output.write_all(bytes),
        Request::Seek(ms) => output.write_all(&ms.to_le_bytes()),
        Request::Loop(on) | Request::Mute(on) => output.write_all(&[u8::from(on)]),
        Request::Volume(percent) => output.write_all(&[percent]),
        _ => Ok(()),
    });
    result.map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { VideoError::Timeout } else { VideoError::BackendFault })
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoError { Unavailable, UnsupportedCodec, InvalidMedia, Timeout, BackendFault, Cancelled }

#[derive(Debug, PartialEq, Eq)]
pub enum Response {
    Available,
    Ready(u64),
    Frame { pts_ms: u64, width: u32, height: u32, rgba: Vec<u8> },
    Ended,
    Error(VideoError),
    /// The file has a sound track: whether it plays. Sent before `Ready`, and again if the sound is lost.
    Sound(bool),
}

pub fn write_response(output: &mut impl Write, response: &Response) -> Result<(), VideoError> {
    let (tag, len) = match response {
        Response::Available => (1, 2),
        Response::Ready(_) => (2, 8),
        Response::Frame { width, height, rgba, .. } => {
            if !(1..=4096).contains(width) || !(1..=4096).contains(height)
                || *width as usize * *height as usize * 4 != rgba.len() { return Err(VideoError::BackendFault); }
            (3, 16 + rgba.len())
        }
        Response::Ended => (4, 0),
        Response::Error(_) => (5, 1),
        Response::Sound(_) => (6, 1),
    };
    let mut header = [0; 5];
    header[0] = tag;
    header[1..].copy_from_slice(&(len as u32).to_le_bytes());
    let result = output.write_all(&header).and_then(|_| match response {
        Response::Available => output.write_all(&1u16.to_le_bytes()),
        Response::Ready(ms) => output.write_all(&ms.to_le_bytes()),
        Response::Frame { pts_ms, width, height, rgba } => {
            output.write_all(&pts_ms.to_le_bytes())?;
            output.write_all(&width.to_le_bytes())?;
            output.write_all(&height.to_le_bytes())?;
            output.write_all(rgba)
        }
        Response::Ended => Ok(()),
        Response::Sound(on) => output.write_all(&[u8::from(*on)]),
        Response::Error(err) => output.write_all(&[match err {
            VideoError::Unavailable => 1, VideoError::UnsupportedCodec => 2,
            VideoError::InvalidMedia => 3, VideoError::Timeout => 4,
            VideoError::BackendFault => 5, VideoError::Cancelled => 6,
        }]),
    });
    result.map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { VideoError::Timeout } else { VideoError::BackendFault })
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
        (6, 1) => { let mut b = [0]; input.read_exact(&mut b).map_err(|_| VideoError::BackendFault)?; match b[0] { 0 => Ok(Response::Sound(false)), 1 => Ok(Response::Sound(true)), _ => Err(VideoError::BackendFault) } },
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
