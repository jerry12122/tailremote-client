export const hasHtmlMedia = (html) => /<(?:img|svg|picture|canvas|video|object)\b|data:image\//i.test(html);

export function mimeToExt(type) {
  const sub = String(type || '').toLowerCase().split('/')[1]?.split(';')[0]?.split('+')[0] || '';
  if (sub === 'jpeg') return 'jpg';
  if (/^[a-z0-9]+$/.test(sub)) return sub;
  return 'png';
}

async function readAllDirectoryEntries(dirEntry) {
  const reader = dirEntry.createReader();
  const entries = [];
  while (true) {
    const batch = await new Promise((resolve, reject) => reader.readEntries(resolve, reject));
    if (!batch || batch.length === 0) break;
    entries.push(...batch);
  }
  return entries;
}

async function walkEntry(entry, prefix, topLevel, isTopDir, out, onStep) {
  onStep?.();
  if (entry.isFile) {
    const file = await new Promise((resolve, reject) => entry.file(resolve, reject));
    const relPath = prefix ? `${prefix}/${entry.name}` : (file.name || entry.name || 'file');
    out.push({
      isDir: false,
      file,
      name: file.name || entry.name || 'file',
      relPath,
      topLevel,
      isTopDir,
      size: Number(file.size) || 0,
      uploadedBytes: 0,
      status: 'pending',
    });
    return;
  }
  if (entry.isDirectory) {
    const children = await readAllDirectoryEntries(entry);
    const nextPrefix = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (children.length === 0) {
      out.push({
        isDir: true,
        file: null,
        name: entry.name || 'folder',
        relPath: nextPrefix,
        topLevel,
        isTopDir: true,
        size: 0,
        uploadedBytes: 0,
        status: 'pending',
      });
      return;
    }
    for (const child of children) {
      await walkEntry(child, nextPrefix, topLevel, true, out, onStep);
    }
  }
}

export async function collectDroppedItems(entries, fallbackFiles, onStep) {
  const items = [];
  const topLevelNames = [];
  if (entries.length > 0) {
    for (const entry of entries) {
      const name = entry.name || 'file';
      const isDir = Boolean(entry.isDirectory);
      topLevelNames.push({ name, isDir });
      await walkEntry(entry, '', name, isDir, items, onStep);
    }
    return { items, topLevelNames };
  }

  const seenTop = new Set();
  for (const file of fallbackFiles) {
    const relPath = file.webkitRelativePath || file.name || 'file';
    const slash = relPath.indexOf('/');
    const isTopDir = slash > 0;
    const topLevel = isTopDir ? relPath.slice(0, slash) : relPath;
    if (!seenTop.has(topLevel)) {
      seenTop.add(topLevel);
      topLevelNames.push({ name: topLevel, isDir: isTopDir });
    }
    items.push({
      file,
      relPath,
      topLevel,
      isTopDir,
      size: Number(file.size) || 0,
      uploadedBytes: 0,
      status: 'pending',
    });
  }
  return { items, topLevelNames };
}

export function extractClipboardData(dt) {
  if (!dt) return { kind: 'empty' };
  // A pasted folder shows up in dt.files as an unreadable zero-byte File; only its entry can be walked.
  // Entries must be taken now: the DataTransfer is emptied once the paste handler returns.
  const entries = Array.from(dt.items || [])
    .map((item) => item.webkitGetAsEntry?.())
    .filter(Boolean);
  const rawFiles = Array.from(dt.files || []);
  if (!rawFiles.length && dt.items) {
    for (const item of dt.items) {
      if (item.kind === 'file') {
        const f = item.getAsFile();
        if (f) rawFiles.push(f);
      }
    }
  }
  if (rawFiles.length) {
    const ts = Date.now();
    const files = rawFiles.map((file, i) => {
      if (file.name && file.name.trim()) return file;
      const ext = mimeToExt(file.type);
      const suffix = rawFiles.length > 1 ? `-${i + 1}` : '';
      return new File([file], `clipboard-${ts}${suffix}.${ext}`, {
        type: file.type,
        lastModified: file.lastModified,
      });
    });
    return entries.some((entry) => entry.isDirectory) ? { kind: 'files', files, entries } : { kind: 'files', files };
  }
  const html = dt.getData('text/html');
  const text = dt.getData('text/plain');
  if (html && (hasHtmlMedia(html) || !text)) return { kind: 'html', html, text };
  if (text) return { kind: 'text', text };
  return { kind: 'empty' };
}

export async function readClipboardPayload(clipboard) {
  if (!clipboard) return null;
  try {
    if (typeof clipboard.read === 'function') {
      const items = await clipboard.read();
      for (const item of items) {
        const imgType =
          item.types.find((type) => type === 'image/png') ||
          item.types.find((type) => type === 'image/jpeg') ||
          item.types.find((type) => type.startsWith('image/'));
        if (imgType) {
          const blob = await item.getType(imgType);
          const ext = mimeToExt(imgType);
          const file = new File([blob], `clipboard-${Date.now()}.${ext}`, { type: imgType });
          return { kind: 'files', files: [file] };
        }
      }
      let cachedPlainText;
      const getPlainText = async (preferredItem) => {
        if (preferredItem?.types.includes('text/plain')) {
          return await (await preferredItem.getType('text/plain')).text();
        }
        if (cachedPlainText === undefined) {
          const textItem = items.find((i) => i.types.includes('text/plain'));
          cachedPlainText = textItem ? await (await textItem.getType('text/plain')).text() : '';
        }
        return cachedPlainText;
      };
      let firstText = '';
      for (const item of items) {
        if (item.types.includes('text/html')) {
          const html = await (await item.getType('text/html')).text();
          const text = await getPlainText(item);
          if (html && (hasHtmlMedia(html) || !text)) {
            return { kind: 'html', html, text };
          }
          if (!firstText && text) firstText = text;
        }
      }
      const text = firstText || await getPlainText();
      if (text) return { kind: 'text', text };
      if (typeof clipboard.readText === 'function') {
        try {
          const fallbackText = await clipboard.readText();
          if (fallbackText) return { kind: 'text', text: fallbackText };
        } catch {}
      }
      return { kind: 'empty' };
    }
    if (typeof clipboard.readText !== 'function') return null;
    const text = await clipboard.readText();
    if (text) return { kind: 'text', text };
    return { kind: 'empty' };
  } catch {
    return null;
  }
}

export function copyTextViaExecCommand(text) {
  if (typeof document === 'undefined' || typeof document.execCommand !== 'function' || typeof document.createElement !== 'function') {
    return false;
  }
  const ta = document.createElement('textarea');
  ta.value = text;
  ta.setAttribute?.('readonly', '');
  ta.style.cssText = 'position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none;font-size:16px';
  document.body.append(ta);
  ta.focus?.({ preventScroll: true });
  ta.select?.();
  ta.setSelectionRange?.(0, text.length);
  let ok = false;
  try {
    ok = Boolean(document.execCommand('copy'));
  } catch {}
  ta.value = '';
  ta.remove?.();
  return ok;
}

export async function copyTextToClipboard(text) {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {}
  }
  return copyTextViaExecCommand(text);
}
