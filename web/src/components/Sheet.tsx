/**
 * A full-screen sheet over the app: the pause menu, the lab, About and errors.
 *
 * It is a modal `<dialog>`, so the browser keeps focus and the screen reader
 * inside it, and Escape closes it. It opens on mount and closes by unmounting.
 * Unmounting does not give the focus back, on purpose: a game reads Enter as
 * Start only while no button has the focus (see input.ts).
 */
import { useEffect, useId, useRef, type ReactNode } from "react";

export function Sheet({
  title,
  className,
  onClose,
  children,
}: {
  title: string;
  /** Added to the sheet's own class, to lay out its content. */
  className?: string;
  /** Asked for by Escape, or the system's back gesture. */
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    if (ref.current?.open === false) {
      ref.current.showModal();
    }
  }, []);
  return (
    <dialog
      ref={ref}
      className="overlay"
      aria-labelledby={titleId}
      onCancel={(event) => {
        // The parent unmounts the sheet, so the browser must not close it too.
        event.preventDefault();
        onClose();
      }}
    >
      <div className={className ? `sheet ${className}` : "sheet"}>
        <h2 id={titleId}>{title}</h2>
        {children}
      </div>
    </dialog>
  );
}
