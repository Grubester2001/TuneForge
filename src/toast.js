// A small notice at the bottom of the page, for messages from TuneForge
// (download progress and results, see src/downloader.rs).
//
// NEW IN THIS PORT. main.rs calls `window.__tuneforgeToast(text, sticky)`:
// `sticky` keeps the notice until the next call (progress), otherwise it
// fades out after a few seconds (results).
(() => {
  if (window.__tuneforgeToast) return;

  const HIDE_AFTER_MS = 6000;
  let box = null;
  let hideTimer = null;

  /** The notice element, created on first use (and again if the page dropped it). */
  const element = () => {
    if (box?.isConnected) return box;
    box = document.createElement('div');
    box.id = 'tuneforge-toast';
    box.setAttribute('role', 'status');
    Object.assign(box.style, {
      position: 'fixed',
      left: '50%',
      bottom: '96px',
      transform: 'translateX(-50%)',
      zIndex: '10000',
      maxWidth: '60vw',
      padding: '10px 16px',
      borderRadius: '8px',
      background: 'rgba(33, 33, 33, 0.95)',
      color: '#fff',
      font: '14px Roboto, Arial, sans-serif',
      boxShadow: '0 4px 12px rgba(0, 0, 0, 0.5)',
      pointerEvents: 'none',
    });
    document.body.appendChild(box);
    return box;
  };

  window.__tuneforgeToast = (text, sticky) => {
    const notice = element();
    notice.textContent = String(text);
    notice.style.display = 'block';
    clearTimeout(hideTimer);
    hideTimer = sticky ? null : setTimeout(() => (notice.style.display = 'none'), HIDE_AFTER_MS);
  };
})();
