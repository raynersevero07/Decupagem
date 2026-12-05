/**
 * Abrir vídeo por link (ex.: links assinados do CloudFront).
 *
 * O vídeo é baixado para ~/Downloads/Decupagem e depois aberto como um
 * arquivo local normal — assim waveform, detecções, OCR e exportação XML
 * funcionam igual a um arquivo do disco (e o link pode expirar sem problema).
 */
import { isTauriRuntime } from '../utils/common.js';

let modal: HTMLDivElement | null = null;
let currentJobId: string | null = null;

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> = {},
  style = ''
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  Object.assign(e, props);
  if (style) e.style.cssText = style;
  return e;
}

function build(): HTMLDivElement {
  const root = el('div', { id: 'openUrlModal', className: 'modal' });
  const box = el('div', { className: 'modal-content' }, 'width:min(640px,92vw);padding:20px;');

  const close = el('span', { className: 'modal-close', innerHTML: '&times;' });
  const title = el('h3', { textContent: 'Abrir vídeo por link' }, 'margin:0 0 10px;font-size:14px;');
  const hint = el(
    'p',
    { textContent: 'Cole o link do vídeo (ex.: link .mp4 do CloudFront). Ele será baixado para Downloads › Decupagem e aberto.' },
    'margin:0 0 10px;font-size:11px;opacity:.75;line-height:1.4;'
  );

  const row = el('div', {}, 'display:flex;gap:8px;');
  const input = el(
    'input',
    { type: 'text', id: 'openUrlInput', placeholder: 'https://…', spellcheck: false, autocomplete: 'off' },
    'flex:1;padding:8px;font-size:12px;background:var(--bg-primary);color:var(--text-primary);border:1px solid var(--border-color, #444);border-radius:5px;'
  );
  const pasteBtn = el('button', { type: 'button', className: 'modal-btn-secondary', textContent: 'Colar' }, 'flex:0 0 auto;');
  row.append(input, pasteBtn);

  const progWrap = el('div', {}, 'display:none;margin-top:12px;');
  const progTrack = el('div', {}, 'height:6px;background:rgba(255,255,255,.1);border-radius:3px;overflow:hidden;');
  const progBar = el('div', {}, 'height:100%;width:0%;background:var(--accent-blue);transition:width .2s;');
  progTrack.append(progBar);
  const status = el('div', {}, 'margin-top:6px;font-size:11px;opacity:.8;');
  progWrap.append(progTrack, status);

  const error = el('div', {}, 'display:none;margin-top:10px;font-size:11px;color:#ff6b6b;');

  const buttons = el('div', { className: 'modal-buttons' });
  const cancelBtn = el('button', { type: 'button', className: 'modal-btn-secondary', textContent: 'Cancelar' });
  const openBtn = el('button', { type: 'button', className: 'modal-btn-primary', textContent: 'Baixar e abrir' });
  buttons.append(cancelBtn, openBtn);

  box.append(close, title, hint, row, progWrap, error, buttons);
  root.append(box);
  document.body.append(root);

  const setBusy = (busy: boolean) => {
    input.disabled = busy;
    pasteBtn.disabled = busy;
    openBtn.disabled = busy;
    progWrap.style.display = busy ? 'block' : 'none';
    cancelBtn.textContent = busy ? 'Cancelar download' : 'Cancelar';
  };
  const showError = (msg: string) => {
    error.textContent = msg;
    error.style.display = msg ? 'block' : 'none';
  };

  const hide = async () => {
    if (currentJobId) {
      try {
        const { invoke } = await import('@tauri-apps/api/tauri');
        await invoke('cancel_job', { jobId: currentJobId });
      } catch {}
    }
    root.classList.remove('show');
  };

  close.addEventListener('click', () => void hide());
  cancelBtn.addEventListener('click', () => void hide());
  root.addEventListener('mousedown', (e) => {
    if (e.target === root && !currentJobId) void hide();
  });

  pasteBtn.addEventListener('click', async () => {
    try {
      const t = (await navigator.clipboard.readText()).trim();
      if (t) input.value = t;
    } catch {
      showError('Não consegui ler a área de transferência. Clique no campo e use Cmd+V.');
    }
    input.focus();
  });

  const start = async () => {
    const url = input.value.trim();
    showError('');
    if (!/^https?:\/\/\S+$/i.test(url)) {
      showError('Cole um link válido começando com https://');
      return;
    }

    const [{ invoke }, { listen }] = await Promise.all([
      import('@tauri-apps/api/tauri'),
      import('@tauri-apps/api/event'),
    ]);

    const jobId = `url-${Date.now()}`;
    currentJobId = jobId;
    setBusy(true);
    progBar.style.width = '0%';
    status.textContent = 'Conectando…';

    const unlisten = await listen<{ job_id: string; percent: number }>('url-download-progress', (ev) => {
      if (ev.payload.job_id !== jobId) return;
      const p = Math.max(0, Math.min(100, ev.payload.percent));
      progBar.style.width = `${p}%`;
      status.textContent = `Baixando… ${p.toFixed(1)}%`;
    });

    try {
      const path = await invoke<string>('download_url', { jobId, url });
      currentJobId = null;
      status.textContent = 'Abrindo…';
      root.classList.remove('show');
      const { loadVideo } = await import('../pipeline/load-video.js');
      await loadVideo(path);
    } catch (e) {
      const msg = String(e);
      if (msg !== 'cancelado') showError(msg);
    } finally {
      unlisten();
      currentJobId = null;
      setBusy(false);
    }
  };

  openBtn.addEventListener('click', () => void start());
  input.addEventListener('keydown', (e) => {
    e.stopPropagation(); // não dispara atalhos do app enquanto digita
    if (e.key === 'Enter') void start();
    if (e.key === 'Escape') void hide();
  });

  (root as any)._reset = () => {
    input.value = '';
    showError('');
    setBusy(false);
  };
  return root;
}

export function openUrlModal() {
  if (!isTauriRuntime()) {
    alert('Abrir por link só está disponível no app instalado.');
    return;
  }
  if (!modal) modal = build();
  if (!currentJobId) (modal as any)._reset?.();
  modal.classList.add('show');
  (modal.querySelector('#openUrlInput') as HTMLInputElement | null)?.focus();
}
