/**
 * Ao fechar o app: se houver vídeos baixados por link (Downloads/Decupagem),
 * pergunta quais apagar. O Rust segura o fechamento e emite
 * "app-close-requested"; a resposta volta pelo comando `finish_close`.
 */
import { isTauriRuntime } from '../utils/common.js';
import { confirmLeaveVideo } from '../io/embedded-save.js';

type DownloadedVideo = { path: string; name: string; size: number };

let modal: HTMLDivElement | null = null;
let open = false;

function fmtSize(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(0)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

async function finish(deletePaths: string[]) {
  const { invoke } = await import('@tauri-apps/api/tauri');
  await invoke('finish_close', { deletePaths });
}

function show(videos: DownloadedVideo[]) {
  modal?.remove();
  open = true;

  const root = document.createElement('div');
  root.className = 'modal show';
  root.id = 'closeDownloadsModal';
  root.style.zIndex = '5000';

  const box = document.createElement('div');
  box.className = 'modal-content';
  box.style.cssText = 'width:min(560px,92vw);padding:20px;';

  const title = document.createElement('h3');
  title.textContent = 'Apagar vídeos baixados?';
  title.style.cssText = 'margin:0 0 6px;font-size:14px;';

  const hint = document.createElement('p');
  hint.textContent = 'Estes vídeos foram baixados por link para Downloads › Decupagem. Marque os que quer apagar antes de sair.';
  hint.style.cssText = 'margin:0 0 12px;font-size:11px;opacity:.75;line-height:1.4;';

  const list = document.createElement('div');
  list.style.cssText = 'max-height:240px;overflow-y:auto;border:1px solid rgba(255,255,255,.1);border-radius:6px;padding:4px 0;';

  const checks: { cb: HTMLInputElement; v: DownloadedVideo }[] = [];
  for (const v of videos) {
    const row = document.createElement('label');
    row.style.cssText = 'display:flex;align-items:center;gap:10px;padding:6px 10px;font-size:12px;cursor:pointer;';
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    cb.checked = true;
    const name = document.createElement('span');
    name.textContent = v.name;
    name.style.cssText = 'flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;';
    const size = document.createElement('span');
    size.textContent = fmtSize(v.size);
    size.style.cssText = 'opacity:.6;font-variant-numeric:tabular-nums;';
    row.append(cb, name, size);
    list.append(row);
    checks.push({ cb, v });
  }

  const total = document.createElement('div');
  total.style.cssText = 'margin-top:8px;font-size:11px;opacity:.7;';
  const updateTotal = () => {
    const sel = checks.filter((c) => c.cb.checked);
    const bytes = sel.reduce((a, c) => a + c.v.size, 0);
    total.textContent = sel.length
      ? `${sel.length} selecionado(s) · ${fmtSize(bytes)} serão liberados`
      : 'Nenhum selecionado';
    delBtn.disabled = sel.length === 0;
  };

  const buttons = document.createElement('div');
  buttons.className = 'modal-buttons';
  const cancelBtn = document.createElement('button');
  cancelBtn.type = 'button';
  cancelBtn.className = 'modal-btn-secondary';
  cancelBtn.textContent = 'Cancelar';
  const keepBtn = document.createElement('button');
  keepBtn.type = 'button';
  keepBtn.className = 'modal-btn-secondary';
  keepBtn.textContent = 'Manter e sair';
  const delBtn = document.createElement('button');
  delBtn.type = 'button';
  delBtn.className = 'modal-btn-warning';
  delBtn.textContent = 'Apagar e sair';
  buttons.append(cancelBtn, keepBtn, delBtn);

  checks.forEach((c) => c.cb.addEventListener('change', updateTotal));
  updateTotal();

  const close = () => {
    root.remove();
    modal = null;
    open = false;
  };
  cancelBtn.addEventListener('click', close);
  keepBtn.addEventListener('click', () => void finish([]));
  delBtn.addEventListener('click', async () => {
    const paths = checks.filter((c) => c.cb.checked).map((c) => c.v.path);
    // Solta o arquivo do player antes de apagar
    const player = document.querySelector('video') as HTMLVideoElement | null;
    if (player) {
      player.pause();
      player.removeAttribute('src');
      player.load();
    }
    await finish(paths);
  });
  root.addEventListener('keydown', (e) => {
    e.stopPropagation();
    if (e.key === 'Escape') close();
  });

  box.append(title, hint, list, total, buttons);
  root.append(box);
  document.body.append(root);
  modal = root;
  delBtn.focus();
}

export async function setupCloseDownloadsPrompt() {
  if (!isTauriRuntime()) return;
  const [{ listen }, { invoke }] = await Promise.all([
    import('@tauri-apps/api/event'),
    import('@tauri-apps/api/tauri'),
  ]);
  await listen('app-close-requested', async () => {
    if (open) return;
    open = true;
    // 1) Anotações não salvas no vídeo aberto
    let proceed = false;
    try {
      proceed = await confirmLeaveVideo('sair');
    } catch (e) {
      console.error('[CLOSE] falha ao salvar anotações:', e);
      proceed = true;
    }
    open = false;
    if (!proceed) return;
    // 2) Vídeos baixados por link
    try {
      const videos = await invoke<DownloadedVideo[]>('list_downloaded_videos');
      if (!videos.length) {
        await finish([]);
        return;
      }
      show(videos);
    } catch (e) {
      console.error('[CLOSE] falha ao listar vídeos baixados:', e);
      await finish([]);
    }
  });
}
