/**
 * Play Queue drawer (`z-[60]`) combining `@dnd-kit` drag-and-drop reordering,
 * configurable horizontal swipe gestures (swipe-right to promote/queue next,
 * swipe-left to remove), chunked context-queue rendering, inline Undo banner,
 * and a docked `SubSheetMiniTransport`.
 *
 * Layering:
 * - Renders at `z-[60]` above `NowPlayingSheet` (`z-50`) and below
 *   `DiagnosticsModal` (`z-[70]`), `CarModeOverlay` (`z-[72]`), and
 *   `SleepTimerModal` (`z-[76]`).
 * - Actively dragged rows elevate to `z-20` within the drawer's stacking context.
 * - Focus trapping and capture-phase `Escape` dismissal are wired via
 *   `useDialogFocusTrap`.
 *
 * Cross-layer callers/consumers:
 * - Reads `queue`, `tracksByUri`, `queueSwipeRightEnabled`,
 *   `queueSwipeLeftEnabled`, `notice`, and `noticeAction` from `useMarcyStore`.
 * - Mutates queue via `jumpToQueueItem`, `removeQueueItem`, `promoteQueueItem`,
 *   `reorderQueue`, and `clearUserQueue`.
 * - Docks `SubSheetMiniTransport` at the bottom (in-flow `shrink-0` footer).
 *
 * Critical invariants:
 * - `unifiedIdx` maps both `userQueue` (`0..userQueue.length - 1`) and
 *   `contextQueue` (`userQueue.length + i`) into a single backend index space.
 * - Horizontal swipe tracking must bail out on `[data-drag-handle='true']` and
 *   while `anyDragging` is true so `@dnd-kit` reorder drags never collide with
 *   row swipes.
 * - While dragging, the scroll container switches to `overflow-y-hidden` to
 *   prevent accidental scroll fighting.
 * - `swipedRef` suppresses the click-to-jump handler when a touch ended as a
 *   horizontal swipe (`|clamped| > 12px`).
 */
import { useEffect, useMemo, useRef, useState } from "react";
import {
  DndContext,
  type DragEndEvent,
  KeyboardSensor,
  PointerSensor,
  TouchSensor,
  closestCenter,
  useSensor,
  useSensors,
} from "@dnd-kit/core";
import {
  SortableContext,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  ChevronDown,
  GripVertical,
  ListPlus,
  Shuffle,
  Trash2,
  X,
} from "lucide-react";
import type { AudioTrackItem } from "../../api/audio";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { formatTime } from "../../utils/format";
import { TrackArtwork } from "../common/TrackArtwork";
import { SubSheetMiniTransport } from "./SubSheetMiniTransport";

/** Flattened queue entry mapping `@dnd-kit` item IDs to unified backend queue indices. */
interface SortableQueueItem {
  id: string;
  unifiedIdx: number;
  section: "user" | "context";
  track: AudioTrackItem;
}

/**
 * Single draggable and horizontally swipeable queue row.
 *
 * Gesture thresholds:
 * - Horizontal lock engages once `|dx| > 10px` and `|dx| > |dy| * 1.15`.
 * - Clamped horizontal travel is `[-104px, +104px]` (gated by swipe toggles).
 * - Release triggers `onPromote` (swipe right) at `> 64px` or `onRemove`
 *   (swipe left) at `< -64px`.
 * - The drag handle uses `touch-none` and `data-drag-handle="true"` so
 *   `onTouchStart` skips swipe tracking when reordering.
 */
function SortableQueueRow({
  item,
  artHash,
  swipeRightEnabled,
  swipeLeftEnabled,
  anyDragging,
  onJump,
  onRemove,
  onPromote,
}: {
  item: SortableQueueItem;
  artHash: string | null;
  swipeRightEnabled: boolean;
  swipeLeftEnabled: boolean;
  anyDragging: boolean;
  onJump: (idx: number) => void;
  onRemove: (idx: number) => void;
  onPromote: (idx: number, title: string) => void;
}) {
  const {
    attributes,
    listeners,
    setNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({ id: item.id });

  const [swipeX, setSwipeX] = useState(0);
  const [isSwiping, setIsSwiping] = useState(false);
  const touchStartX = useRef<number | null>(null);
  const touchStartY = useRef<number | null>(null);
  const horizontalLock = useRef(false);
  const swipedRef = useRef(false);

  // Cancel any in-progress swipe offset whenever this row or another begins dragging.
  useEffect(() => {
    if (isDragging || anyDragging) {
      setSwipeX(0);
      setIsSwiping(false);
      touchStartX.current = null;
      touchStartY.current = null;
      horizontalLock.current = false;
    }
  }, [isDragging, anyDragging]);

  const dndStyle = {
    transform: CSS.Transform.toString(transform),
    transition,
  };

  const resetSwipe = () => {
    touchStartX.current = null;
    touchStartY.current = null;
    horizontalLock.current = false;
    setIsSwiping(false);
    setSwipeX(0);
  };

  const rightTriggered = swipeRightEnabled && swipeX > 64;
  const leftTriggered = swipeLeftEnabled && swipeX < -64;

  return (
    <div
      ref={setNodeRef}
      style={dndStyle}
      onTouchStart={(e) => {
        swipedRef.current = false;
        horizontalLock.current = false;
        const target = e.target as HTMLElement | null;
        if (
          anyDragging ||
          (!swipeRightEnabled && !swipeLeftEnabled) ||
          target?.closest("[data-drag-handle='true']")
        ) {
          touchStartX.current = null;
          touchStartY.current = null;
          return;
        }
        touchStartX.current = e.touches[0]?.clientX ?? null;
        touchStartY.current = e.touches[0]?.clientY ?? null;
      }}
      onTouchMove={(e) => {
        if (
          anyDragging ||
          isDragging ||
          touchStartX.current === null ||
          touchStartY.current === null
        ) {
          return;
        }
        const curX = e.touches[0]?.clientX ?? touchStartX.current;
        const curY = e.touches[0]?.clientY ?? touchStartY.current;
        const dx = curX - touchStartX.current;
        const dy = curY - touchStartY.current;

        if (!horizontalLock.current) {
          if (Math.abs(dx) > 10 && Math.abs(dx) > Math.abs(dy) * 1.15) {
            horizontalLock.current = true;
            setIsSwiping(true);
          } else {
            return;
          }
        }

        const minX = swipeLeftEnabled ? -104 : 0;
        const maxX = swipeRightEnabled ? 104 : 0;
        const clamped = Math.max(minX, Math.min(maxX, dx));
        if (Math.abs(clamped) > 12) {
          swipedRef.current = true;
        }
        setSwipeX(clamped);
      }}
      onTouchEnd={() => {
        if (anyDragging || isDragging) {
          resetSwipe();
          return;
        }
        if (horizontalLock.current) {
          if (swipeRightEnabled && swipeX > 64) {
            onPromote(item.unifiedIdx, item.track.title);
          } else if (swipeLeftEnabled && swipeX < -64) {
            onRemove(item.unifiedIdx);
          }
        }
        resetSwipe();
      }}
      onTouchCancel={resetSwipe}
      className={`relative overflow-hidden rounded-xl select-none touch-pan-y [-webkit-touch-callout:none] ${
        isDragging ? "z-20" : ""
      }`}
    >
      {/* Background reveal panels for horizontal swipes */}
      {swipeX !== 0 && !isDragging && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-between rounded-xl px-4">
          <div
            className={`flex items-center gap-2 text-xs font-bold transition-opacity ${
              swipeX > 0 && swipeRightEnabled ? "opacity-100" : "opacity-0"
            } ${rightTriggered ? "text-[#F87171]" : "text-white/75"}`}
          >
            <ListPlus size={18} />
            <span>Add to Queue</span>
          </div>
          <div
            className={`flex items-center gap-2 text-xs font-bold transition-opacity ${
              swipeX < 0 && swipeLeftEnabled ? "opacity-100" : "opacity-0"
            } ${leftTriggered ? "text-[#EF4444]" : "text-white/75"}`}
          >
            <span>Remove</span>
            <Trash2 size={17} />
          </div>
        </div>
      )}

      {/* Foreground Sliding Row: Song · Desktop/Fallback Remove · 6-dot Drag Handle */}
      <div
        style={{
          transform: swipeX !== 0 ? `translateX(${swipeX}px)` : undefined,
          transition: isSwiping ? "none" : "transform 160ms ease",
        }}
        className={`group relative flex min-h-[60px] items-center gap-2 rounded-xl border px-2.5 py-1.5 transition ${
          isDragging
            ? "scale-[1.02] border-[#EF4444] bg-[#241317] shadow-2xl"
            : swipeX > 0
              ? "border-[#991B1B]/70 bg-[#170E10]"
              : swipeX < 0
                ? "border-danger/70 bg-[#190D0F]"
                : "border-[#2A1619]/70 bg-[#110C0D] hover:bg-[#161012]"
        }`}
      >
        <button
          type="button"
          onClick={() => {
            if (swipedRef.current) {
              swipedRef.current = false;
              return;
            }
            onJump(item.unifiedIdx);
          }}
          className="flex min-w-0 flex-1 items-center gap-3 text-left"
        >
          <TrackArtwork
            artHash={artHash}
            mediaType={item.track.mediaType}
            className="h-11 w-11"
            rounded="lg"
          />
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-semibold text-white">
              {item.track.title}
            </div>
            <div className="truncate text-xs text-[#A1A1AA]">
              {item.track.artist || "Unknown Artist"} ·{" "}
              {formatTime(item.track.durationMs)}
            </div>
          </div>
        </button>

        {/* Keep remove button keyboard-accessible (sr-only until focused) when swipe-left is enabled; visible on desktop hover */}
        <button
          type="button"
          onClick={() => onRemove(item.unifiedIdx)}
          className={
            swipeLeftEnabled
              ? "sr-only focus:not-sr-only focus:flex md:not-sr-only md:flex h-10 w-10 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] md:opacity-0 transition hover:bg-white/10 hover:text-danger-soft md:group-hover:opacity-100 focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
              : "flex h-10 w-10 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] transition hover:bg-white/10 hover:text-danger-soft focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
          }
          aria-label={`Remove ${item.track.title} from queue`}
          title="Remove"
        >
          <Trash2 size={16} />
        </button>

        <button
          type="button"
          data-drag-handle="true"
          {...attributes}
          {...listeners}
          className="flex h-12 w-11 shrink-0 cursor-grab items-center justify-center rounded-lg text-[#A1A1AA] touch-none active:cursor-grabbing hover:text-white"
          aria-label={`Drag to reorder ${item.track.title}`}
        >
          <GripVertical size={18} />
        </button>
      </div>
    </div>
  );
}

/**
 * Outer shell that mounts `QueueDrawerContent` only while `queueOpen` is true.
 */
export function QueueDrawer() {
  const open = useMarcyStore((s) => s.queueOpen);
  if (!open) return null;
  return <QueueDrawerContent />;
}

/**
 * Active content for the Play Queue drawer (`z-[60]`). Renders up to 100
 * context-queue rows initially (expanding in +100 chunks) to keep DOM and
 * `@dnd-kit` sortable overhead bounded on large libraries.
 */
function QueueDrawerContent() {
  const queue = useMarcyStore((s) => s.queue);
  const tracksByUri = useMarcyStore((s) => s.tracksByUri);
  const queueSwipeRightEnabled = useMarcyStore(
    (s) => s.queueSwipeRightEnabled
  );
  const queueSwipeLeftEnabled = useMarcyStore((s) => s.queueSwipeLeftEnabled);
  const notice = useMarcyStore((s) => s.notice);
  const noticeAction = useMarcyStore((s) => s.noticeAction);
  const clearBanner = useMarcyStore((s) => s.clearBanner);

  const setQueueOpen = useMarcyStore((s) => s.setQueueOpen);
  const jumpToQueueItem = useMarcyStore((s) => s.jumpToQueueItem);
  const removeQueueItem = useMarcyStore((s) => s.removeQueueItem);
  const promoteQueueItem = useMarcyStore((s) => s.promoteQueueItem);
  const reorderQueue = useMarcyStore((s) => s.reorderQueue);
  const clearUserQueue = useMarcyStore((s) => s.clearUserQueue);

  const [visibleCount, setVisibleCount] = useState(100);
  const [anyDragging, setAnyDragging] = useState(false);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(true, dialogRef, () => setQueueOpen(false));

  // Touch delay (80ms, 5px tolerance) distinguishes vertical scroll / horizontal
  // swipe gestures from intentional drag-handle reorders.
  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
    useSensor(TouchSensor, {
      activationConstraint: { delay: 80, tolerance: 5 },
    }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates })
  );

  // Flatten userQueue followed by the visible slice of contextQueue so both
  // sections share one SortableContext and unified backend index space.
  const items: SortableQueueItem[] = useMemo(() => {
    if (!queue) return [];
    const list: SortableQueueItem[] = [];
    queue.userQueue.forEach((track, idx) => {
      list.push({
        id: `q-u-${idx}-${track.uri}`,
        unifiedIdx: idx,
        section: "user",
        track,
      });
    });
    const ctxLimit = Math.min(visibleCount, queue.contextQueue.length);
    for (let i = 0; i < ctxLimit; i += 1) {
      const unifiedIdx = queue.userQueue.length + i;
      const track = queue.contextQueue[i];
      list.push({
        id: `q-c-${unifiedIdx}-${track.uri}`,
        unifiedIdx,
        section: "context",
        track,
      });
    }
    return list;
  }, [queue, visibleCount]);

  const userItems = items.filter((i) => i.section === "user");
  const contextItems = items.filter((i) => i.section === "context");
  const current = queue?.current ?? null;
  const currentArtHash = current ? tracksByUri[current.uri]?.artHash ?? null : null;
  const totalCtx = queue?.contextQueue.length ?? 0;

  const handleDragEnd = (event: DragEndEvent) => {
    setAnyDragging(false);
    const { active, over } = event;
    if (!over || active.id === over.id) return;
    const fromItem = items.find((i) => i.id === active.id);
    const toItem = items.find((i) => i.id === over.id);
    if (!fromItem || !toItem) return;
    void reorderQueue(fromItem.unifiedIdx, toItem.unifiedIdx);
  };

  const hintParts: string[] = ["Drag ⋮⋮"];
  if (queueSwipeRightEnabled) hintParts.push("Swipe right: Queue");
  if (queueSwipeLeftEnabled) hintParts.push("Swipe left: Remove");

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Play Queue"
      className="fixed inset-0 z-[60] flex flex-col bg-black/95 pt-safe pb-safe backdrop-blur-md md:items-center md:justify-center md:bg-black/80 md:p-6"
    >
      <div className="flex h-full w-full flex-col overflow-hidden bg-[#090607] md:h-[85vh] md:max-w-2xl md:rounded-3xl md:border md:border-[#2A1619] md:shadow-2xl">
        {/* Header */}
        <header className="flex shrink-0 items-center justify-between gap-2 border-b border-[#2A1619] px-4 py-3">
          <button
            type="button"
            onClick={() => setQueueOpen(false)}
            className="flex h-11 w-11 shrink-0 items-center justify-center rounded-full text-white hover:bg-white/10 md:hidden"
            aria-label="Close Queue"
          >
            <ChevronDown size={24} />
          </button>
          <div className="min-w-0 flex-1">
            <h2 className="text-lg font-bold text-white">Queue</h2>
            <p className="text-[11px] text-[#A1A1AA] md:hidden">
              {hintParts.join(" · ")}
            </p>
          </div>
          <button
            type="button"
            onClick={() => setQueueOpen(false)}
            className="hidden md:flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
            aria-label="Close Queue"
          >
            <X size={20} />
          </button>
        </header>

        <div
          className={`flex-1 px-4 py-4 space-y-5 marcy-scroll ${
            anyDragging ? "overflow-y-hidden" : "overflow-y-auto"
          }`}
        >
          {/* Now Playing */}
          {current && (
            <section>
              <div className="mb-2 text-xs font-bold uppercase tracking-wider text-[#F87171]">
                Now Playing
              </div>
              <div className="flex items-center gap-3 rounded-2xl border border-[#991B1B]/60 bg-[#1A0C0F] p-3">
                <TrackArtwork
                  artHash={currentArtHash}
                  mediaType={current.mediaType}
                  className="h-12 w-12"
                  rounded="lg"
                  isPlaying
                />
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm font-bold text-white">
                    {current.title}
                  </div>
                  <div className="truncate text-xs text-[#A1A1AA]">
                    {current.artist}
                  </div>
                </div>
                <span className="text-xs tabular-nums text-[#F87171]">
                  {formatTime(current.durationMs)}
                </span>
              </div>
            </section>
          )}

          {items.length === 0 ? (
            <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-6 text-center text-sm text-[#A1A1AA]">
              Up Next is empty. Queue tracks from Search or Library.
            </div>
          ) : (
            <DndContext
              sensors={sensors}
              collisionDetection={closestCenter}
              onDragStart={() => setAnyDragging(true)}
              onDragCancel={() => setAnyDragging(false)}
              onDragEnd={handleDragEnd}
            >
              <SortableContext
                items={items.map((i) => i.id)}
                strategy={verticalListSortingStrategy}
              >
                {userItems.length > 0 && (
                  <section className="space-y-2">
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-bold uppercase tracking-wider text-white">
                        Next in Queue ({userItems.length})
                      </span>
                      <button
                        type="button"
                        onClick={() => void clearUserQueue()}
                        className="rounded-lg px-2.5 py-1 text-xs font-semibold text-[#F87171] hover:bg-[#991B1B]/20"
                      >
                        Clear
                      </button>
                    </div>
                    <div className="space-y-1.5">
                      {userItems.map((item) => (
                        <SortableQueueRow
                          key={item.id}
                          item={item}
                          artHash={tracksByUri[item.track.uri]?.artHash ?? null}
                          swipeRightEnabled={queueSwipeRightEnabled}
                          swipeLeftEnabled={queueSwipeLeftEnabled}
                          anyDragging={anyDragging}
                          onJump={(idx) => void jumpToQueueItem(idx)}
                          onRemove={(idx) => void removeQueueItem(idx)}
                          onPromote={(idx, title) =>
                            void promoteQueueItem(idx, title)
                          }
                        />
                      ))}
                    </div>
                  </section>
                )}

                {contextItems.length > 0 && (
                  <section className="space-y-2">
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
                        Next From: {queue?.contextLabel || "Library"} ({totalCtx}
                        )
                      </span>
                      {queue?.shuffleEnabled && (
                        <span className="flex shrink-0 items-center gap-1 rounded-full bg-[#991B1B]/30 px-2 py-0.5 text-[10px] font-bold text-[#F87171]">
                          <Shuffle size={11} />
                          True Shuffle
                        </span>
                      )}
                    </div>
                    <div className="space-y-1.5">
                      {contextItems.map((item) => (
                        <SortableQueueRow
                          key={item.id}
                          item={item}
                          artHash={tracksByUri[item.track.uri]?.artHash ?? null}
                          swipeRightEnabled={queueSwipeRightEnabled}
                          swipeLeftEnabled={queueSwipeLeftEnabled}
                          anyDragging={anyDragging}
                          onJump={(idx) => void jumpToQueueItem(idx)}
                          onRemove={(idx) => void removeQueueItem(idx)}
                          onPromote={(idx, title) =>
                            void promoteQueueItem(idx, title)
                          }
                        />
                      ))}
                    </div>

                    {totalCtx > visibleCount && (
                      <button
                        type="button"
                        onClick={() => setVisibleCount((n) => n + 100)}
                        className="mt-2 min-h-[44px] w-full rounded-xl border border-[#2A1619] bg-[#110C0D] text-xs font-semibold text-[#F87171] hover:bg-[#161012]"
                      >
                        Show {Math.min(100, totalCtx - visibleCount)} more (
                        {totalCtx - visibleCount} remaining)
                      </button>
                    )}
                  </section>
                )}
              </SortableContext>
            </DndContext>
          )}
        </div>

        {/* Inline Undo / contextual notice banner pinned above SubSheetMiniTransport */}
        {notice && noticeAction && (
          <div
            role="status"
            aria-live="polite"
            className="flex shrink-0 items-center justify-between gap-2 border-t border-[#2A1619] bg-[#161012] px-4 py-2 text-xs text-white"
          >
            <span className="truncate">{notice}</span>
            <button
              type="button"
              onClick={() => {
                // Capture action before clearBanner() unmounts this notice row.
                const action = noticeAction.onAction;
                clearBanner();
                action();
              }}
              className="min-h-[36px] shrink-0 rounded-lg px-3 text-xs font-bold text-[#F87171] hover:bg-white/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
            >
              {noticeAction.label}
            </button>
          </div>
        )}

        <SubSheetMiniTransport />
      </div>
    </div>
  );
}
