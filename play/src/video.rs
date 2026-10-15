//! pixels/winit video: 160x144 RGBA surface, vsync present mode,
//! exact GB frame pacing.
//!
//! The core produces frames at 59.7275 Hz; the display runs at whatever
//! it runs at (60/120/144 Hz fixed, or VRR). Presentation is vsync-locked
//! (Fifo) so the surface cannot tear; turbo opts out of that. Emulation
//! and presentation stay decoupled, and the surface always shows the
//! latest complete frame.

use std::sync::Arc;
use std::time::Duration;
use winit::window::Window;

/// Game Boy screen dimensions and default window scale.
pub const WIDTH: u32 = 160;
/// Game Boy screen dimensions and default window scale.
pub const HEIGHT: u32 = 144;
/// Game Boy screen dimensions and default window scale.
pub const SCALE: u32 = 4;

/// Exact GB frame period: 70224 dots at 4194304 Hz (59.7275 Hz).
/// The old minifb loop slept 16.667 ms (60.00 Hz), drifting a frame
/// every ~2.2 s even on a perfect panel.
pub const FRAME_PERIOD: Duration = Duration::from_nanos(16_742_706);

/// Build the window (owned, so `pixels` can borrow it for its lifetime).
///
/// # Errors
///
/// Returns the OS error when it refuses to create the window.
pub fn build_window(
  elwt: &winit::event_loop::ActiveEventLoop,
  title: &str,
) -> Result<Arc<Window>, winit::error::OsError> {
  use winit::dpi::LogicalSize;
  let window = elwt.create_window(
    Window::default_attributes()
      .with_title(title)
      .with_inner_size(LogicalSize::new(WIDTH * SCALE, HEIGHT * SCALE)),
  )?;
  Ok(Arc::new(window))
}

/// Build the pixel surface. `AutoVsync` (Fifo) by default: present
/// blocks for vblank, which is the only mode that cannot tear. The
/// turbo path switches away from it live, so `set_present_mode` owns
/// every subsequent change. Returns the surface plus a readable mode
/// name for logging; `present_mode()` is read back because pixels
/// degrades unsupported modes.
///
/// # Errors
///
/// Returns the pixels error when the pixel surface cannot be created on this
/// window.
pub fn build_pixels(
  window: &Arc<Window>,
) -> Result<(pixels::Pixels<'static>, &'static str), pixels::Error> {
  use pixels::wgpu::PresentMode;
  let size = window.inner_size();
  let pixels = pixels::PixelsBuilder::new(WIDTH, HEIGHT, {
    pixels::SurfaceTexture::new(
      size.width,
      size.height,
      std::sync::Arc::clone(window),
    )
  })
  .present_mode(PresentMode::AutoVsync)
  .build()?;
  let mode = present_name(pixels.present_mode());
  Ok((pixels, mode))
}

/// Human-readable present-mode name for logging.
pub fn present_name(mode: pixels::wgpu::PresentMode) -> &'static str {
  use pixels::wgpu::PresentMode;
  match mode {
    PresentMode::Mailbox => "mailbox",
    PresentMode::Fifo | PresentMode::AutoVsync => "vsync",
    PresentMode::Immediate | PresentMode::AutoNoVsync => "no-vsync",
    PresentMode::FifoRelaxed => "driver default",
  }
}

/// Copy BGR555 words into an RGBA frame (opaque).
pub fn blit_bgr555(frame: &mut [u8], pixels: &[u16]) {
  debug_assert_eq!(frame.len(), pixels.len() * 4);
  for (dst, &p) in frame.as_chunks_mut::<4>().0.iter_mut().zip(pixels.iter()) {
    let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
    dst[0] = expand(p & 0x1F);
    dst[1] = expand((p >> 5) & 0x1F);
    dst[2] = expand((p >> 10) & 0x1F);
    dst[3] = 0xFF;
  }
}
