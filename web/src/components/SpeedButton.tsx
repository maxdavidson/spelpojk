import { useCallback } from "react";
import { getStats } from "../emulator/debugStore";
import { speedChip, type Speed } from "../emulator/pacingModes";
import { usePolled } from "./usePolled";

/** The game's speed on the bar, with the lock or the speed reached. A tap changes it. */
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
    () => speedChip(getStats()?.ticksPerFrame ?? 0, speed, framesPerSecond()),
    [speed, framesPerSecond],
  );
  const text = usePolled(read);
  return (
    <button
      className="speed-button"
      aria-label={`Speed ${text}: tap to change`}
      onClick={onCycle}
    >
      {text}
    </button>
  );
}
