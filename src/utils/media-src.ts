import { getPlatformFromUA } from './common.js';

/**
 * URL para o <video> tocar um arquivo local.
 * No macOS usa o servidor local com Range (comando `media_url`), porque o
 * protocolo asset:// do Tauri 1 falha com vídeos grandes no WebKit.
 * Nos outros sistemas mantém o convertFileSrc de sempre.
 */
export async function mediaSrc(path: string): Promise<string> {
  const { invoke, convertFileSrc } = await import('@tauri-apps/api/tauri');
  if (getPlatformFromUA() === 'darwin') {
    try {
      return await invoke<string>('media_url', { path });
    } catch (e) {
      console.warn('[PLAYER] media_url falhou, usando asset://', e);
    }
  }
  return convertFileSrc(path);
}
