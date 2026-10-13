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

  useEffect(() => {
    const canvas = canvasRef.current;
    onCanvas(canvas);
    return () => onCanvas(null);
  }, [onCanvas]);

  // Sizing is CSS alone (`object-fit: contain` in styles.css): the browser
  // fits the canvas to the wrap, so no resize observer or style writes run.

  return (
    <div className="screen-wrap" data-booting={booting}>
      <canvas
        ref={canvasRef}
        className="screen"
        width={SCREEN_WIDTH}
        height={SCREEN_HEIGHT}
      />
    </div>
  );
}
