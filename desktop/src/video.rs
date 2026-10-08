//! pixels/winit video: 160x144 RGBA surface, mailbox present mode,
//! exact GB frame pacing.
//!
//! The core produces frames at 59.7275 Hz; the display runs at whatever
//! it runs at (60/120/144 Hz fixed, or VRR). There is deliberately no
//! rate negotiation: emulation and presentation are decoupled, and the
//! surface shows the latest complete frame (mailbox: no tearing,
//! minimal latency; VRR panels adapt on their own).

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
pub fn build_window(
  elwt: &winit::event_loop::ActiveEventLoop,
  title: &str,
) -> Arc<Window> {
  use winit::dpi::LogicalSize;
  Arc::new(
    elwt
      .create_window(
        Window::default_attributes()
          .with_title(title)
          .with_inner_size(LogicalSize::new(WIDTH * SCALE, HEIGHT * SCALE)),
      )
      .expect("failed to open window"),
  )
}

/// Build the pixel surface, preferring mailbox (VRR-friendly,
/// tear-free) and falling back to vsync where mailbox is unavailable.
/// Returns the surface plus a human-readable mode name for logging.
/// (pixels itself degrades unsupported modes to AutoVsync, so the
/// reported mode is read back from the built surface.)
pub fn build_pixels(
  window: &Arc<Window>,
) -> (pixels::Pixels<'static>, &'static str) {
  use pixels::wgpu::PresentMode;
  let size = window.inner_size();
  let mut pixels = pixels::PixelsBuilder::new(WIDTH, HEIGHT, {
    pixels::SurfaceTexture::new(
      size.width,
      size.height,
      std::sync::Arc::clone(window),
    )
  })
  .present_mode(PresentMode::Mailbox)
  .build()
  .expect("pixel surface must build");
  let mode = present_name(pixels.present_mode());
  (pixels, mode)
}

/// Human-readable present-mode name for logging.
pub fn present_name(mode: pixels::wgpu::PresentMode) -> &'static str {
  use pixels::wgpu::PresentMode;
  match mode {
    PresentMode::Mailbox => "mailbox",
    PresentMode::Fifo | PresentMode::AutoVsync => "vsync",
    PresentMode::Immediate | PresentMode::AutoNoVsync => "no-vsync",
    _ => "driver default",
  }
}

/// Copy BGR555 words into an RGBA frame (opaque).
pub fn blit_bgr555(frame: &mut [u8], pixels: &[u16]) {
  debug_assert_eq!(frame.len(), pixels.len() * 4);
  for (dst, &p) in frame.chunks_exact_mut(4).zip(pixels.iter()) {
    let expand = |c: u16| (((c << 3) | (c >> 2)) & 0xFF) as u8;
    dst[0] = expand(p & 0x1F);
    dst[1] = expand((p >> 5) & 0x1F);
    dst[2] = expand((p >> 10) & 0x1F);
    dst[3] = 0xFF;
  }
}
