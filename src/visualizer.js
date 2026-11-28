// =============================================================================
// visualizer.js — draw the music over the player (bars or a wave).
//
// ORIGIN
//   The "visualizer" plugin (src/plugins/visualizer): a `<canvas id=
//   "visualizer">` at the top of `#player`, fed by the page's audio graph
//   (src/audio.js), resized with the player.
//
// DIFFERENCES FROM THE ORIGINAL
//   * The drawing is written here, not taken from the `vudio`, `wave` and
//     `butterchurn` libraries:
//       "vudio" -> frequency bars, "wave" -> the waveform.
//     "butterchurn" (Milkdrop presets, a large WebGL library) is not
//     included and draws bars.
//   * Drawing pauses while the music is paused or the window is hidden, so
//     an idle app uses no CPU for it.
//
// Settings come from Rust as `window.__ytmVisualizerConfig = { type }`.
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmVisualizer) return;
  window.__ytmVisualizer = true;

  const config = Object.assign({ type: 'vudio' }, window.__ytmVisualizerConfig);
  const mode = config.type === 'wave' ? 'wave' : 'bars';
  if (config.type === 'butterchurn') {
    console.warn('[ytm-visualizer] "butterchurn" is not included; drawing bars');
  }

  const CSS = '#visualizer{position:absolute;z-index:1;background-color:black;pointer-events:none}';

  /** Find or create the canvas at the top of `#player`. */
  const getCanvas = () => {
    const player = document.querySelector('#player');
    if (!player) return null;
    let canvas = document.querySelector('#visualizer');
    if (!canvas) {
      canvas = document.createElement('canvas');
      canvas.id = 'visualizer';
      player.prepend(canvas);
      // Keep the drawing surface the size of the player.
      const fit = () => {
        canvas.width = Math.max(1, Math.ceil(player.clientWidth));
        canvas.height = Math.max(1, Math.ceil(player.clientHeight));
      };
      fit();
      new ResizeObserver(fit).observe(player);
    }
    return canvas;
  };

  /** Draw one frame of `data` (bytes 0-255) into `ctx`. */
  const draw = (ctx, data, width, height) => {
    ctx.clearRect(0, 0, width, height);
    if (mode === 'wave') {
      ctx.lineWidth = 3;
      ctx.strokeStyle = 'rgba(255,255,255,0.85)';
      ctx.beginPath();
      data.forEach((v, i) => {
        const x = (i / (data.length - 1)) * width;
        const y = (v / 255) * height;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.stroke();
      return;
    }
    // Bars: low frequencies on the left, mirrored glow-less columns.
    const bars = Math.min(64, data.length);
    const gap = 2;
    const barWidth = Math.max(1, width / bars - gap);
    ctx.fillStyle = 'rgba(255,255,255,0.85)';
    for (let i = 0; i < bars; i++) {
      const h = (data[i] / 255) * height * 0.9;
      ctx.fillRect(i * (barWidth + gap), height - h, barWidth, h);
    }
  };

  const start = ({ context, output }) => {
    const analyser = context.createAnalyser();
    analyser.fftSize = mode === 'wave' ? 2048 : 256;
    output.connect(analyser); // a tap: the sound itself is unchanged
    const data = new Uint8Array(analyser.frequencyBinCount);
    const video = () => document.querySelector('video');

    let frame = 0;
    const loop = () => {
      frame = 0;
      const canvas = getCanvas();
      const ctx = canvas?.getContext('2d');
      if (!ctx || video()?.paused || document.hidden) return; // resumed by `wake`
      if (mode === 'wave') analyser.getByteTimeDomainData(data);
      else analyser.getByteFrequencyData(data);
      draw(ctx, data, canvas.width, canvas.height);
      frame = requestAnimationFrame(loop);
    };
    const wake = () => {
      if (!frame) frame = requestAnimationFrame(loop);
    };
    document.addEventListener('playing', wake, true);
    document.addEventListener('visibilitychange', wake);
    wake();
  };

  const boot = () => {
    const style = document.createElement('style');
    style.id = 'ytm-visualizer-style';
    style.textContent = CSS;
    document.head.appendChild(style);
    window.__ytmAudio?.onReady(start);
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot, { once: true });
  } else {
    boot();
  }
})();
