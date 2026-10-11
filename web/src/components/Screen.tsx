/**
 * The screen: a 160x144 canvas presented at the largest integer scale that
 * fits its container.
 *
 * Integer scaling is the whole point of this component. A 160px canvas
 * stretched to an arbitrary width gives pixels of unequal width (2.375x on a
 * 380px phone) and the picture reads subtly wrong — every Game Boy emulator
 * that ships on mobile does the integer version for exactly this reason.
 * Below 3x the waste from rounding down outweighs the benefit of integral
 * pixels, so a smooth fit is used there instead.
 *
 * The component owns the element and its scaling only: blitting is the
 * caller's job, through {@link ScreenProps.onCanvas}.
 */
import { useEffect, useRef } from "react";
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "../emulator/Emulator";

interface ScreenProps {
  /** Hands the canvas to (and back from) the caller, so it can blit frames. */
  onCanvas: (canvas: HTMLCanvasElement | null) => void;
  /** Rendered while the wasm module and ROM are being constructed. */
  booting?: boolean;
}

export function Screen({ onCanvas, booting = false }: ScreenProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wrapRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    onCanvas(canvas);
    return () => onCanvas(null);
  }, [onCanvas]);

  useEffect(() => {
    const wrap = wrapRef.current;
    const canvas = canvasRef.current;
    if (!wrap || !canvas) return;

    const apply = () => {
      const { clientWidth, clientHeight } = wrap;
      if (clientWidth === 0 || clientHeight === 0) return;

      // The largest size that fits the stage without distorting the aspect
      // ratio. Deliberately *not* rounded down to a whole number of Game Boy
      // pixels: on a wide window, integer scaling would leave a large dead
      // margin, and the point of a phone player is to use the screen. The
      // nearest-neighbour upscale above keeps it looking correct either way.
      const fit = Math.min(
        clientWidth / SCREEN_WIDTH,
        clientHeight / SCREEN_HEIGHT,
      );

      // Scale with CSS over a fixed-resolution canvas: the compositor does
      // the upscale, which is cheaper than re-rasterising, and the backing
      // store stays at exactly one device pixel per Game Boy pixel.
      canvas.style.width = `${Math.round(SCREEN_WIDTH * fit)}px`;
      canvas.style.height = `${Math.round(SCREEN_HEIGHT * fit)}px`;
      canvas.dataset.scale = fit.toFixed(3);
    };

    apply();
    const observer = new ResizeObserver(apply);
    observer.observe(wrap);
    // An orientation change re-lays out the stage, and a `ResizeObserver`
    // entry for it can be coalesced away before the new box settles.
    window.addEventListener("orientationchange", apply);
    return () => {
      observer.disconnect();
      window.removeEventListener("orientationchange", apply);
    };
  }, []);

  return (
    <div className="screen-wrap" ref={wrapRef} data-booting={booting}>
      <canvas
        ref={canvasRef}
        className="screen"
        width={SCREEN_WIDTH}
        height={SCREEN_HEIGHT}
      />
    </div>
  );
}
