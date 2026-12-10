import { useRef, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import { capturePointerSafe } from "../api/remote";
import {
  computeMinimapViewportRect,
  minimapNormToPanOffset,
  type StagePanOffset,
  type StageViewportMetrics,
} from "../utils/stageViewportEngine";

export interface StageMinimapProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  metrics: StageViewportMetrics;
  minimapCanvasRef: RefObject<HTMLCanvasElement | null>;
  onChangePanOffset: (nextPan: StagePanOffset) => void;
  onCloseMinimap?: () => void;
}

/**
 * Bottom-right `160px` live overview minimap (`StageMinimap`).
 * Displays a real-time ~14fps downsampled thumbnail from `CrispFrameRenderer` alongside the
 * crisp white current-viewport box, supporting immediate click & drag navigation.
 */
export function StageMinimap({
  t,
  metrics,
  minimapCanvasRef,
  onChangePanOffset,
  onCloseMinimap,
}: StageMinimapProps) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const dragActiveRef = useRef<boolean>(false);

  const aspect = metrics.frameWidth / Math.max(1, metrics.frameHeight);
  const mapWidth =
    aspect >= 1 ? 160 : Math.min(160, Math.max(68, Math.round(168 * aspect)));
  const mapHeight =
    aspect >= 1 ? Math.min(160, Math.max(52, Math.round(160 / aspect))) : 168;
  const cardWidth = Math.max(120, mapWidth);
  const vpBox = computeMinimapViewportRect(metrics);
  const scalePercent = Math.round(metrics.effectivePhysicalScale * 100);

  const jumpToClientPoint = (clientX: number, clientY: number) => {
    const el = trackRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const nx = (clientX - rect.left) / rect.width;
    const ny = (clientY - rect.top) / rect.height;
    onChangePanOffset(minimapNormToPanOffset(nx, ny, metrics));
  };

  const handlePointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    e.preventDefault();
    if ((e.target as HTMLElement | null)?.closest("button")) return;
    dragActiveRef.current = true;
    capturePointerSafe(e.currentTarget, e.pointerId);
    jumpToClientPoint(e.clientX, e.clientY);
  };

  const handlePointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (!dragActiveRef.current) return;
    jumpToClientPoint(e.clientX, e.clientY);
  };

  const handlePointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    dragActiveRef.current = false;
  };

  return (
    <div
      className="kr-kuku-floating-ctl"
      onPointerDown={(e) => e.stopPropagation()}
      style={{
        position: "absolute",
        right: 16,
        bottom: 16,
        width: cardWidth,
        zIndex: 26,
        borderRadius: 10,
        overflow: "hidden",
        background: "rgba(12, 15, 24, 0.88)",
        backdropFilter: "blur(12px)",
        WebkitBackdropFilter: "blur(12px)",
        border: "1px solid rgba(255, 255, 255, 0.2)",
        boxShadow: "0 12px 32px rgba(0, 0, 0, 0.58)",
        userSelect: "none",
        pointerEvents: "auto",
      }}
    >
      <div
        style={{
          height: 20,
          padding: "0 6px 0 8px",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          background: "rgba(255, 255, 255, 0.05)",
          borderBottom: "1px solid rgba(255, 255, 255, 0.1)",
          fontSize: 10,
          fontWeight: 600,
          color: "rgba(228, 228, 231, 0.9)",
          fontVariantNumeric: "tabular-nums",
        }}
      >
        <span>
          {t("stage.minimapHeader", { scale: `${scalePercent}%` })}
        </span>
        {onCloseMinimap && (
          <button
            type="button"
            title={t("stage.minimapHideTitle")}
            aria-label={t("stage.minimapHideTitle")}
            onClick={(e) => {
              e.stopPropagation();
              onCloseMinimap();
            }}
            style={{
              border: "none",
              background: "transparent",
              color: "rgba(228, 228, 231, 0.72)",
              fontSize: 11,
              lineHeight: 1,
              padding: "1px 3px",
              cursor: "pointer",
              borderRadius: 4,
            }}
          >
            ×
          </button>
        )}
      </div>

      <div
        ref={trackRef}
        role="slider"
        aria-label={t("stage.minimapAriaLabel")}
        aria-valuenow={scalePercent}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        style={{
          position: "relative",
          width: mapWidth,
          height: mapHeight,
          margin: "0 auto",
          cursor: "crosshair",
          touchAction: "none",
          background: "#05070d",
          overflow: "hidden",
        }}
      >
        <canvas
          ref={minimapCanvasRef}
          style={{
            width: "100%",
            height: "100%",
            display: "block",
            objectFit: "fill",
            pointerEvents: "none",
          }}
        />
        <div
          style={{
            position: "absolute",
            left: `${vpBox.leftPct}%`,
            top: `${vpBox.topPct}%`,
            width: `${vpBox.widthPct}%`,
            height: `${vpBox.heightPct}%`,
            border: "1.6px solid #ffffff",
            borderRadius: 2.5,
            background: "rgba(99, 102, 241, 0.16)",
            boxShadow: "0 0 0 999px rgba(0, 0, 0, 0.42), 0 0 8px rgba(255, 255, 255, 0.35)",
            pointerEvents: "none",
          }}
        />
      </div>
    </div>
  );
}
