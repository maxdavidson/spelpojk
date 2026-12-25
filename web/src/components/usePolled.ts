import { useEffect, useState } from "react";

/**
 * A value read once a second, for a readout. It is read here, in the component
 * that shows it, so that only that component renders when it changes. It is read
 * again at once when `read` changes.
 */
export function usePolled<T>(read: () => T): T {
  const [value, setValue] = useState(read);
  useEffect(() => {
    const update = () => setValue(() => read());
    update();
    const id = window.setInterval(update, 1000);
    return () => window.clearInterval(id);
  }, [read]);
  return value;
}
