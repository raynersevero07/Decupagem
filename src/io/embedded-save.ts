/**
 * "Salvar anotações no vídeo": grava os segmentos no metadado "comment"
 * do arquivo (via ExifTool, sem reprocessar o vídeo). Ao reabrir o vídeo,
 * o Decupagem oferece importar — igual às anotações que vêm do vMix.
 */
import { G } from '../globals.js';
import { DOM } from '../dom/refs.js';
import { isTauriRuntime } from '../utils/common.js';
import { buildExportText } from '../segments/index.js';
import { runSidecar } from '../ffmpeg/index.js';
import { encodeEmbedData } from './embed-format.js';
import type { ImportedDraft } from '../types.js';

const WRITABLE_EXTS = ['mp4', 'mov', 'm4v'];

let savedKey = '[]';
let saving = false;

export function currentDrafts(): ImportedDraft[] {
  return [...G.state.segments]
    .sort((a, b) => a.in - b.in)
    .map((seg) => {
      const cfg = G.state.tags.find((t) => t.tag === seg.tag);
      const isSingle = !!(seg.isSingle || cfg?.type === 'single');
      return {
        tagName: seg.tag === 'BLOCO' ? 'BLOCO' : cfg?.name || seg.tag,
        type: isSingle ? 'single' : 'toggle',
        inMs: Math.round(seg.in),
        outMs: Math.round(isSingle ? seg.in : seg.out),
        notes: seg.notes || '',
      } as ImportedDraft;
    });
}

/** Marca o estado atual como "salvo" (chamado ao abrir vídeo e após salvar). */
export function markAnnotationsSaved() {
  savedKey = JSON.stringify(currentDrafts());
}

export function hasUnsavedAnnotations(): boolean {
  if (!G.currentMediaOriginalPath) return false;
  return JSON.stringify(currentDrafts()) !== savedKey;
}

export function canWriteToCurrentVideo(): boolean {
  const p = G.currentMediaOriginalPath || '';
  const ext = p.split('.').pop()?.toLowerCase() || '';
  return !!p && WRITABLE_EXTS.includes(ext);
}

/** Avisa o Rust se há vídeo aberto (para perguntar ao fechar o app). */
export async function syncVideoOpenFlag() {
  if (!isTauriRuntime()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/tauri');
    await invoke('set_video_open', { open: !!G.currentMediaOriginalPath });
  } catch {}
}

function toast(message: string, ok = true) {
  const t = document.createElement('div');
  t.textContent = message;
  t.style.cssText = `position:fixed;top:50px;right:16px;z-index:6000;padding:12px 16px;border-radius:8px;font-size:12px;
    background:var(--bg-secondary);color:var(--text-primary);border:1px solid ${ok ? 'var(--accent-blue)' : '#e53e3e'};
    box-shadow:0 4px 12px rgba(0,0,0,.5);`;
  document.body.append(t);
  setTimeout(() => t.remove(), 3500);
}

/**
 * Grava as anotações no vídeo aberto. Retorna true se salvou.
 * O player é solto durante a gravação e recarregado na mesma posição.
 */
export async function saveAnnotationsToVideo(opts: { silent?: boolean; reload?: boolean } = {}): Promise<boolean> {
  const reload = opts.reload !== false;
  const path = G.currentMediaOriginalPath;
  if (!isTauriRuntime() || !path) {
    if (!opts.silent) alert('Abra um vídeo primeiro.');
    return false;
  }
  if (!canWriteToCurrentVideo()) {
    alert('Só dá para salvar anotações dentro de vídeos MP4, MOV ou M4V. Use Exportar TXT para este arquivo.');
    return false;
  }
  if (saving) return false;
  saving = true;

  const drafts = currentDrafts();
  const wasPlaying = !DOM.player.paused;
  const resumeAt = DOM.player.currentTime || 0;

  let ok = false;
  const overlay = document.createElement('div');
  overlay.className = 'modal show';
  overlay.style.zIndex = '5500';
  overlay.innerHTML =
    '<div class="modal-content" style="padding:20px 28px;font-size:13px;">Salvando anotações no vídeo…</div>';
  document.body.append(overlay);

  try {
    const [{ appDataDir, join }, { createDir, writeTextFile, removeFile }] = await Promise.all([
      import('@tauri-apps/api/path'),
      import('@tauri-apps/api/fs'),
    ]);
    const tempDir = await join(await appDataDir(), 'decupagem-temp');
    await createDir(tempDir, { recursive: true });
    const tmp = await join(tempDir, `comment-${Date.now()}.txt`);

    // Solta o arquivo do player (o ExifTool reescreve o arquivo)
    try { DOM.player.pause(); } catch {}
    DOM.player.removeAttribute('src');
    DOM.player.load();

    let args: string[];
    if (drafts.length) {
      const text = `${buildExportText().trim()}\n\n${encodeEmbedData(drafts)}\n`;
      await writeTextFile(tmp, text);
      args = ['-overwrite_original', '-m', `-ItemList:Comment<=${tmp}`, `-UserData:Comment<=${tmp}`, path];
    } else {
      args = ['-overwrite_original', '-m', '-ItemList:Comment=', '-UserData:Comment=', path];
    }

    const res = await runSidecar('exiftool', args);
    try { await removeFile(tmp); } catch {}

    if (res.code !== 0) {
      throw new Error((res.stderr || res.stdout || `código ${res.code}`).trim());
    }

    markAnnotationsSaved();
    ok = true;
    if (!opts.silent) {
      toast(drafts.length ? `${drafts.length} anotações salvas no vídeo.` : 'Anotações removidas do vídeo.');
    }
    return true;
  } catch (e) {
    console.error('[SAVE] falha ao salvar anotações no vídeo:', e);
    alert(`Não consegui salvar as anotações no vídeo:\n${String((e as Error)?.message ?? e)}`);
    return false;
  } finally {
    overlay.remove();
    saving = false;
    // Recarrega se pedido, ou se falhou (o vídeo continua aberto)
    if ((reload || !ok) && G.currentMediaOriginalPath === path) {
      try {
        const { mediaSrc } = await import('../utils/media-src.js');
        DOM.player.src = await mediaSrc(path);
        DOM.player.load();
        DOM.player.addEventListener(
          'loadedmetadata',
          () => {
            DOM.player.currentTime = resumeAt;
            if (wasPlaying) void DOM.player.play().catch(() => {});
          },
          { once: true }
        );
      } catch (e) {
        console.error('[SAVE] falha ao recarregar o player:', e);
      }
    }
  }
}

/** Pergunta Salvar / Não salvar / Cancelar. */
export function askSaveAnnotations(actionLabel: string): Promise<'save' | 'discard' | 'cancel'> {
  return new Promise((resolve) => {
    const root = document.createElement('div');
    root.className = 'modal show';
    root.style.zIndex = '5200';
    const box = document.createElement('div');
    box.className = 'modal-content';
    box.style.cssText = 'width:min(480px,92vw);padding:20px;';

    const title = document.createElement('h3');
    title.textContent = 'Salvar anotações no vídeo?';
    title.style.cssText = 'margin:0 0 6px;font-size:14px;';
    const n = G.state.segments.length;
    const msg = document.createElement('p');
    msg.textContent = `Há alterações não salvas (${n} anotaç${n === 1 ? 'ão' : 'ões'}). Elas ficam gravadas dentro do arquivo e voltam ao reabrir o vídeo.`;
    msg.style.cssText = 'margin:0 0 4px;font-size:12px;opacity:.8;line-height:1.45;';

    const buttons = document.createElement('div');
    buttons.className = 'modal-buttons';
    const mk = (label: string, cls: string, v: 'save' | 'discard' | 'cancel') => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = cls;
      b.textContent = label;
      b.addEventListener('click', () => { root.remove(); resolve(v); });
      return b;
    };
    const saveBtn = mk(`Salvar e ${actionLabel}`, 'modal-btn-primary', 'save');
    buttons.append(
      mk('Cancelar', 'modal-btn-secondary', 'cancel'),
      mk(`${actionLabel[0].toUpperCase()}${actionLabel.slice(1)} sem salvar`, 'modal-btn-secondary', 'discard'),
      saveBtn
    );
    root.addEventListener('keydown', (e) => {
      e.stopPropagation();
      if (e.key === 'Escape') { root.remove(); resolve('cancel'); }
    });

    box.append(title, msg, buttons);
    root.append(box);
    document.body.append(root);
    saveBtn.focus();
  });
}

/**
 * Antes de sair do vídeo (fechar, abrir outro, sair do app).
 * Retorna false se o usuário cancelou.
 */
export async function confirmLeaveVideo(actionLabel: string): Promise<boolean> {
  if (!hasUnsavedAnnotations()) return true;
  if (!canWriteToCurrentVideo()) return true;
  const choice = await askSaveAnnotations(actionLabel);
  if (choice === 'cancel') return false;
  if (choice === 'save') return await saveAnnotationsToVideo({ silent: true, reload: false });
  return true;
}
