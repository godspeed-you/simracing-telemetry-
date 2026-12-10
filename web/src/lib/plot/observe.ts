// Size and visibility observation for canvas widgets. Offscreen widgets
// skip drawing; observers are disconnected on unmount (no leaks).

export function observe(node: HTMLElement, onSize: (w: number, h: number) => void, onVisible: (v: boolean) => void): () => void {
  const ro = new ResizeObserver((entries) => {
    const e = entries[entries.length - 1];
    if (e) onSize(e.contentRect.width, e.contentRect.height);
  });
  ro.observe(node);
  const io = new IntersectionObserver((entries) => {
    const e = entries[entries.length - 1];
    if (e) onVisible(e.isIntersecting);
  });
  io.observe(node);
  return () => {
    ro.disconnect();
    io.disconnect();
  };
}

let theme: import('./draw').Theme | null = null;

/** Plot colors from CSS custom properties (read once, cached). */
export function plotTheme(): import('./draw').Theme {
  if (theme) return theme;
  const cs = getComputedStyle(document.documentElement);
  const v = (k: string, d: string) => cs.getPropertyValue(k).trim() || d;
  theme = {
    grid: v('--plot-grid', '#1f2733'),
    axis: v('--plot-axis', '#3a4556'),
    text: v('--muted', '#9aa7b8'),
    gap: v('--plot-gap', '#c9a227'),
    invalid: v('--bad', '#ff6b6b'),
    cursor: v('--plot-cursor', '#d7dde6'),
    pinned: v('--accent', '#4aa3ff'),
    font: '11px system-ui, sans-serif',
  };
  return theme;
}
