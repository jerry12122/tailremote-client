export const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** 主機名稱來自別台裝置，所以一律用 textContent，不組 HTML 字串。 */
export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<Omit<HTMLElementTagNameMap[K], 'style'>> & { attrs?: Record<string, string> } = {},
  ...children: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const { attrs, ...rest } = props;
  const node = Object.assign(document.createElement(tag), rest);
  for (const [k, v] of Object.entries(attrs ?? {})) node.setAttribute(k, v);
  node.append(...children);
  return node;
}

export function icon(id: string): SVGSVGElement {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('class', 'icon');
  svg.setAttribute('aria-hidden', 'true');
  const use = document.createElementNS(ns, 'use');
  use.setAttribute('href', `#${id}`);
  svg.append(use);
  return svg;
}

export function button(text: string, onclick: () => unknown, kind = ''): HTMLButtonElement {
  return el('button', { type: 'button', className: `btn ${kind}`, onclick: () => void onclick() }, text);
}

/** 成功回傳 null，失敗回傳可以直接給人看的原因。 */
export async function attempt(action: () => Promise<unknown>): Promise<string | null> {
  try {
    await action();
    return null;
  } catch (e) {
    return String(e);
  }
}
