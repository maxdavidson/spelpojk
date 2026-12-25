import { useEffect, useState, useSyncExternalStore } from "react";
import { GameSession, type SessionState } from "./GameSession";

/** The page's one game session, attached while the component is mounted. */
export function useGameSession(): {
  session: GameSession;
  state: SessionState;
} {
  const [session] = useState(() => new GameSession());
  useEffect(() => session.attach(), [session]);
  const state = useSyncExternalStore(session.subscribe, session.getState);
  return { session, state };
}
