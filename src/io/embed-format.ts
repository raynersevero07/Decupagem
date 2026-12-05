/**
 * Formato das anotações gravadas no metadado "comment" do vídeo.
 * O texto legível (igual ao "Copiar") vem primeiro; no fim vai uma linha
 *   #DECUPAGEM-DATA:<base64 de JSON>
 * com os segmentos exatos (tag, tipo, IN/OUT em ms e notas), para que o
 * vídeo reabra idêntico. Base64 não tem ":" nem dígitos em formato de hora,
 * então o leitor antigo ignora essa linha.
 */
import type { ImportedDraft } from '../types.js';

export const EMBED_MARKER = '#DECUPAGEM-DATA:';

function toBase64Utf8(s: string): string {
  const bytes = new TextEncoder().encode(s);
  let bin = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(bin);
}

function fromBase64Utf8(b64: string): string {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new TextDecoder().decode(bytes);
}

export function encodeEmbedData(drafts: ImportedDraft[]): string {
  return EMBED_MARKER + toBase64Utf8(JSON.stringify({ v: 1, drafts }));
}

/** Se o texto tiver a linha de dados do Decupagem, devolve os segmentos exatos. */
export function decodeEmbedData(text: string): ImportedDraft[] | null {
  const idx = String(text ?? '').lastIndexOf(EMBED_MARKER);
  if (idx < 0) return null;
  const b64 = text.slice(idx + EMBED_MARKER.length).trim().split(/\s/)[0] ?? '';
  try {
    const data = JSON.parse(fromBase64Utf8(b64));
    if (!data || !Array.isArray(data.drafts)) return null;
    return data.drafts
      .filter((d: any) => d && typeof d.inMs === 'number' && typeof d.outMs === 'number')
      .map((d: any) => ({
        tagName: String(d.tagName ?? 'BLOCO'),
        type: d.type === 'single' ? 'single' : 'toggle',
        inMs: Math.max(0, Math.round(d.inMs)),
        outMs: Math.max(0, Math.round(d.outMs)),
        notes: String(d.notes ?? ''),
      }));
  } catch {
    return null;
  }
}
