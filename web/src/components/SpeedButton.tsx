import { useCallback } from "react";
import { speedChip, type Speed } from "../emulator/pacingModes";
import { usePolled } from "./usePolled";

/**
 * The game's speed on the bar, with the speed reached when it falls behind. It is
 * lit away from 1x. A tap changes it.
 */
export function SpeedButton({
  speed,
  framesPerSecond,
  onCycle,
}: {
  speed: Speed;
  framesPerSecond: () => number;
  onCycle: () => void;
}) {
  const read = useCallback(
    () => speedChip(speed, framesPerSecond()),
    [speed, framesPerSecond],
  );
  const text = usePolled(read);
  return (
    <button
      className="capsule-button speed-button"
      data-fast={speed !== 1}
      aria-label={`Speed ${text}: tap to change`}
      onClick={onCycle}
    >
      {text}
    </button>
  );
}
