import { useEffect, useRef } from "react";
import { SCREEN_HEIGHT, SCREEN_WIDTH } from "../emulator/geometry";

/**
 * The 160x144 canvas. Its size and fit are CSS (`object-fit: contain` in
 * src/styles), and blitting is the caller's job through `onCanvas`.
 */
export function Screen({
  onCanvas,
}: {
  /** Hands the canvas to (and back from) the caller, so it can blit frames. */
  onCanvas: (canvas: HTMLCanvasElement | null) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    onCanvas(canvasRef.current);
    return () => onCanvas(null);
  }, [onCanvas]);

  return (
    <canvas
      ref={canvasRef}
      className="screen"
      width={SCREEN_WIDTH}
      height={SCREEN_HEIGHT}
    />
  );
}
