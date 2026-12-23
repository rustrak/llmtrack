import { useEffect, useRef, useState } from 'react';
import { type MouseHandlerDataParam, ReferenceArea } from 'recharts';

/**
 * Dragging over a chart selects from the bucket it starts on to the one it
 * ends on; a click is both at once. Spread `handlers` on the chart and put
 * `area` inside it.
 */
export function useDragSelect(onSelect?: (from: string, to: string) => void) {
  const [drag, setDrag] = useState<{ from: string; to: string } | null>(null);
  const latest = useRef({ drag, onSelect });
  latest.current = { drag, onSelect };
  const dragging = drag !== null;

  // On the window: a drag often ends past the chart's edge.
  useEffect(() => {
    if (!dragging) return;
    const drop = () => {
      const { drag, onSelect } = latest.current;
      setDrag(null);
      if (drag) onSelect?.(drag.from, drag.to);
    };
    window.addEventListener('mouseup', drop);
    return () => window.removeEventListener('mouseup', drop);
  }, [dragging]);

  if (!onSelect) return { handlers: {}, area: null };
  return {
    handlers: {
      onMouseDown: ({ activeLabel }: MouseHandlerDataParam) => {
        if (activeLabel === undefined) return;
        setDrag({ from: String(activeLabel), to: String(activeLabel) });
      },
      onMouseMove: ({ activeLabel }: MouseHandlerDataParam) => {
        if (activeLabel === undefined) return;
        setDrag((now) => now && { ...now, to: String(activeLabel) });
      },
    },
    area:
      drag && drag.from !== drag.to ? (
        <ReferenceArea
          x1={drag.from}
          x2={drag.to}
          fill="var(--chart-1)"
          fillOpacity={0.16}
        />
      ) : null,
  };
}
