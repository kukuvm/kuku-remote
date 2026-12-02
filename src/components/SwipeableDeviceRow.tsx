import { useEffect, useRef, useState, type ReactNode } from "react";
import { triggerHapticSafe } from "../api/remote";

interface SwipeableDeviceRowProps {
  rowKey: string;
  openKey: string | null;
  onOpenKeyChange: (key: string | null) => void;
  deleting?: boolean;
  manageLabel: string;
  deleteLabel: string;
  onManage: () => void;
  onDelete: () => void;
  onTap: () => void;
  children: ReactNode;
}

const ACTION_WIDTH = 144;
const LONG_PRESS_MS = 420;

export function SwipeableDeviceRow({
  rowKey,
  openKey,
  onOpenKeyChange,
  deleting = false,
  manageLabel,
  deleteLabel,
  onManage,
  onDelete,
  onTap,
  children,
}: SwipeableDeviceRowProps) {
  const isOpen = openKey === rowKey;
  const [offsetX, setOffsetX] = useState(0);
  const [dragging, setDragging] = useState(false);
  const [pressing, setPressing] = useState(false);
  const [longPressPulse, setLongPressPulse] = useState(false);

  const startXRef = useRef(0);
  const startYRef = useRef(0);
  const startOffsetRef = useRef(0);
  const startTimeRef = useRef(0);
  const lockedDirRef = useRef<"none" | "horizontal" | "vertical">("none");
  const movedRef = useRef(false);
  const longPressFiredRef = useRef(false);
  const suppressClickRef = useRef(false);
  const longPressTimerRef = useRef<number | null>(null);

  useEffect(() => {
    if (!dragging) {
      setOffsetX(isOpen ? -ACTION_WIDTH : 0);
    }
  }, [isOpen, dragging]);

  useEffect(() => {
    return () => {
      if (longPressTimerRef.current !== null) {
        window.clearTimeout(longPressTimerRef.current);
      }
    };
  }, []);

  const clearLongPress = () => {
    if (longPressTimerRef.current !== null) {
      window.clearTimeout(longPressTimerRef.current);
      longPressTimerRef.current = null;
    }
  };

  const handleTouchStart = (e: React.TouchEvent<HTMLDivElement>) => {
    if (e.touches.length !== 1) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("button")) return;

    const touch = e.touches[0];
    startXRef.current = touch.clientX;
    startYRef.current = touch.clientY;
    startOffsetRef.current = isOpen ? -ACTION_WIDTH : 0;
    startTimeRef.current = performance.now();
    lockedDirRef.current = "none";
    movedRef.current = false;
    longPressFiredRef.current = false;
    setPressing(true);

    clearLongPress();
    longPressTimerRef.current = window.setTimeout(() => {
      longPressTimerRef.current = null;
      if (movedRef.current || lockedDirRef.current !== "none") return;
      longPressFiredRef.current = true;
      suppressClickRef.current = true;
      setPressing(false);
      setDragging(false);
      setOffsetX(0);
      setLongPressPulse(true);
      triggerHapticSafe("medium");
      if (openKey) onOpenKeyChange(null);
      window.setTimeout(() => setLongPressPulse(false), 260);
      onManage();
    }, LONG_PRESS_MS);
  };

  const handleTouchMove = (e: React.TouchEvent<HTMLDivElement>) => {
    if (e.touches.length !== 1 || longPressFiredRef.current) return;
    const touch = e.touches[0];
    const dx = touch.clientX - startXRef.current;
    const dy = touch.clientY - startYRef.current;

    if (Math.hypot(dx, dy) > 8) {
      movedRef.current = true;
      clearLongPress();
      setPressing(false);
    }

    if (lockedDirRef.current === "none") {
      if (Math.abs(dx) > 10 && Math.abs(dx) > Math.abs(dy) * 1.25) {
        lockedDirRef.current = "horizontal";
        setDragging(true);
        if (openKey && openKey !== rowKey) {
          onOpenKeyChange(null);
        }
      } else if (Math.abs(dy) > 10) {
        lockedDirRef.current = "vertical";
      }
    }

    if (lockedDirRef.current === "horizontal") {
      let next = startOffsetRef.current + dx;
      if (next > 0) {
        next = next * 0.18;
      } else if (next < -ACTION_WIDTH) {
        const extra = -ACTION_WIDTH - next;
        next = -ACTION_WIDTH - extra * 0.25;
      }
      setOffsetX(next);
    }
  };

  const handleTouchEnd = () => {
    clearLongPress();
    setPressing(false);

    if (lockedDirRef.current === "horizontal") {
      suppressClickRef.current = true;
      const elapsed = Math.max(16, performance.now() - startTimeRef.current);
      const delta = offsetX - startOffsetRef.current;
      const velocity = delta / elapsed;
      const shouldOpen = offsetX < -52 || velocity < -0.35;
      setDragging(false);
      if (shouldOpen) {
        if (!isOpen) triggerHapticSafe("light");
        setOffsetX(-ACTION_WIDTH);
        onOpenKeyChange(rowKey);
      } else {
        setOffsetX(0);
        if (isOpen) onOpenKeyChange(null);
      }
      lockedDirRef.current = "none";
      window.setTimeout(() => {
        suppressClickRef.current = false;
      }, 80);
      return;
    }

    lockedDirRef.current = "none";
  };

  const revealProgress =
    offsetX < -2 ? Math.min(1, (-offsetX - 2) / 28) : 0;

  return (
    <div
      className={`kr-swipe-row${deleting ? " is-deleting" : ""}`}
      onContextMenu={(e) => {
        e.preventDefault();
        triggerHapticSafe("light");
        onManage();
      }}
    >
      <div
        className="kr-swipe-actions"
        aria-hidden={revealProgress <= 0}
        style={{
          opacity: revealProgress,
          visibility: revealProgress > 0 ? "visible" : "hidden",
          pointerEvents: isOpen ? "auto" : "none",
        }}
      >
        <button
          type="button"
          className="kr-swipe-action-btn manage"
          onClick={(e) => {
            e.stopPropagation();
            triggerHapticSafe("light");
            onOpenKeyChange(null);
            onManage();
          }}
        >
          {manageLabel}
        </button>
        <button
          type="button"
          className="kr-swipe-action-btn delete"
          onClick={(e) => {
            e.stopPropagation();
            triggerHapticSafe("medium");
            onOpenKeyChange(null);
            onDelete();
          }}
        >
          {deleteLabel}
        </button>
      </div>

      <div
        className={`kr-swipe-content${pressing ? " is-pressing" : ""}${
          longPressPulse ? " is-longpress-pulse" : ""
        }${dragging ? " is-dragging" : ""}`}
        style={{
          transform: `translate3d(${offsetX}px, 0, 0)${
            longPressPulse ? " scale(0.972)" : pressing ? " scale(0.988)" : ""
          }`,
        }}
        onTouchStart={handleTouchStart}
        onTouchMove={handleTouchMove}
        onTouchEnd={handleTouchEnd}
        onTouchCancel={handleTouchEnd}
        onClick={(e) => {
          const target = e.target as HTMLElement | null;
          if (target?.closest("button")) return;
          if (suppressClickRef.current) {
            suppressClickRef.current = false;
            return;
          }
          if (isOpen) {
            onOpenKeyChange(null);
            return;
          }
          if (openKey) {
            onOpenKeyChange(null);
            return;
          }
          onTap();
        }}
      >
        {children}
      </div>
    </div>
  );
}
