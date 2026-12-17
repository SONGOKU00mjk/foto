//! Shared-memory buffers for `wl_shm` CPU rendering.

use memmap2::MmapMut;
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, FromRawFd};
use wayland_client::protocol::{wl_buffer, wl_shm, wl_shm_pool};
use wayland_client::{Dispatch, QueueHandle};

pub struct ShmBuffer {
    pub id: u64,
    pub buffer: wl_buffer::WlBuffer,
    pub mmap: MmapMut,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub busy: bool,
    pub retired: bool,
}

impl ShmBuffer {
    /// Copy a tightly packed premultiplied RGBA image into this buffer's
    /// `wl_shm` ARGB8888 (little-endian BGRA) storage.
    pub fn write_rgba(&mut self, rgba: &[u8]) -> Result<(), String> {
        let expected = self.stride as usize * self.height as usize;
        if rgba.len() != expected {
            return Err(format!(
                "framebuffer size mismatch: got {} bytes, expected {expected}",
                rgba.len()
            ));
        }
        rgba_to_argb8888(rgba, &mut self.mmap[..expected]);
        Ok(())
    }
}

/// Convert RGBA8 to little-endian ARGB8888 (BGRA byte order), preserving
/// premultiplied alpha.
pub fn rgba_to_argb8888(src: &[u8], dst: &mut [u8]) {
    debug_assert_eq!(src.len(), dst.len());
    for (src_px, dst_px) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        dst_px[0] = src_px[2];
        dst_px[1] = src_px[1];
        dst_px[2] = src_px[0];
        dst_px[3] = src_px[3];
    }
}

fn create_memfd(name: &str, size: usize) -> io::Result<File> {
    let cname = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad memfd name"))?;
    // SAFETY: the name is a valid NUL-terminated C string.
    let fd = unsafe { libc::memfd_create(cname.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a newly created, owned file descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size as u64)?;
    Ok(file)
}

/// Create a wl_shm buffer backed by an anonymous mmap.
pub fn create_buffer<D>(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<D>,
    width: u32,
    height: u32,
    id: u64,
) -> Result<ShmBuffer, String>
where
    D: Dispatch<wl_shm_pool::WlShmPool, ()> + Dispatch<wl_buffer::WlBuffer, u64> + 'static,
{
    let width = width.max(1);
    let height = height.max(1);
    let stride = width.checked_mul(4).ok_or("buffer stride overflow")?;
    let size = stride.checked_mul(height).ok_or("buffer size overflow")? as usize;
    let file = create_memfd("foto-shm", size).map_err(|e| format!("memfd_create failed: {e}"))?;
    // SAFETY: mapping a fresh memfd of the requested length; the mapping is
    // owned by the returned MmapMut and stays valid after the file is closed.
    let mmap = unsafe { MmapMut::map_mut(&file) }.map_err(|e| format!("mmap failed: {e}"))?;
    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        stride as i32,
        wl_shm::Format::Argb8888,
        qh,
        id,
    );
    pool.destroy();
    Ok(ShmBuffer {
        id,
        buffer,
        mmap,
        width,
        height,
        stride,
        busy: false,
        retired: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_rgba_to_bgra() {
        let src = [10, 20, 30, 40, 50, 60, 70, 80];
        let mut dst = [0u8; 8];
        rgba_to_argb8888(&src, &mut dst);
        assert_eq!(dst, [30, 20, 10, 40, 70, 60, 50, 80]);
    }
}
