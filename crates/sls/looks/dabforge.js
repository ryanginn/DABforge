// Helpers for looks made of a web page, written by DABforge to <folder of looks>/_lib/dabforge.js.
// A page takes them with <script src="../_lib/dabforge.js"></script> and finds them in `DF`.
// They draw on a <canvas> the way the built-in looks draw: sizes in pixels per em, text on its
// baseline, text fitted into a width the same way (smaller, on more lines, then cut with "…").
// See docs/LOOKS.md.
(() => {
  "use strict";
  const W = 320;
  const H = 240;
  const FONTS = [
    "montserrat-extrabold", "montserrat-medium", "anton", "jost-extrabold", "oswald-bold",
    "oswald-medium", "poppins-bold", "poppins-medium", "playfair-extrabold", "playfair-medium",
  ];

  // ------------------------------------------------------------------ fonts and text

  /** The font a setting asks for: `set` when it is a font DABforge has (else the first one), `fallback` when empty. */
  function font(set, fallback) {
    if (!set) return fallback;
    const k = String(set).toLowerCase();
    return FONTS.includes(k) ? k : FONTS[0];
  }

  /** Waits for the fonts to be loaded, so that text is measured with them. */
  async function fonts(...names) {
    await Promise.all(names.map((n) => document.fonts.load(`16px "${n}"`, "AĄ")));
  }

  const measure = document.createElement("canvas").getContext("2d");
  measure.fontKerning = "normal";
  const widths = new Map();

  function width(f, size, text) {
    const key = f + "|" + size + "|" + text;
    let w = widths.get(key);
    if (w === undefined) {
      measure.font = `${size}px "${f}"`;
      w = measure.measureText(text).width;
      if (widths.size > 20000) widths.clear();
      widths.set(key, w);
    }
    return w;
  }

  /** Text with the left end of its baseline at (x, base). */
  function text(ctx, f, size, x, base, s, color) {
    ctx.save();
    ctx.font = `${size}px "${f}"`;
    ctx.fontKerning = "normal";
    ctx.textBaseline = "alphabetic";
    ctx.textAlign = "left";
    ctx.fillStyle = css(color);
    ctx.fillText(s, x, base);
    ctx.restore();
  }

  function centred(ctx, f, size, cx, base, s, color) {
    text(ctx, f, size, cx - width(f, size, s) / 2, base, s, color);
  }

  /** Letter-spaced (labels in capitals). */
  function spacedWidth(f, size, s, spacing) {
    const chars = [...s];
    return chars.reduce((a, c) => a + width(f, size, c), 0) + spacing * (Math.max(chars.length, 1) - 1);
  }

  function spaced(ctx, f, size, x, base, s, color, spacing) {
    for (const c of s) {
      text(ctx, f, size, x, base, c, color);
      x += width(f, size, c) + spacing;
    }
  }

  function ellipsize(f, size, s, maxW) {
    if (width(f, size, s) <= maxW) return s;
    const chars = [...s];
    while (chars.length && width(f, size, chars.join("") + "…") > maxW) chars.pop();
    return chars.join("").trimEnd() + "…";
  }

  const JOINERS = ["&", "+", "/", "x", "feat", "feat.", "ft", "ft.", "featuring", "vs", "vs.", "-", "–"];

  // pieces a line may break after: the words, a word with a slash in two ("SUN/" "THE")
  function pieces(s) {
    const out = [];
    for (const word of s.split(/\s+/).filter(Boolean)) {
      const joiner = JOINERS.includes(word.toLowerCase()) || word.startsWith("(");
      const last = out[out.length - 1];
      const afterComma = !!last && (last.text.endsWith(",") || last.text.endsWith("/"));
      let first = true;
      let rest = word;
      while (rest.length) {
        // after a slash, unless it is inside a short name ("AC/DC")
        let cut = -1;
        for (let i = 0; i < rest.length; i++) {
          if (rest[i] === "/" && i + 1 < rest.length) {
            cut = i + 1;
            break;
          }
        }
        const head = cut < 0 ? rest : rest.slice(0, cut);
        const tail = cut < 0 ? "" : rest.slice(cut);
        const prev = out[out.length - 1];
        const afterSlash = !first && !!prev && [...prev.text.replace(/\/+$/, "")].length >= 3 && [...tail].length + [...head].length >= 3;
        out.push({ text: head, space: first && out.length > 0, parts: (first && (joiner || afterComma)) || afterSlash });
        first = false;
        rest = tail;
      }
    }
    return out;
  }

  /** Greedy: as many pieces on a line as fit. */
  function wrap(f, size, s, maxW) {
    const lines = [];
    let cur = "";
    for (const p of pieces(s)) {
      const cand = cur ? cur + (p.space ? " " : "") + p.text : p.text;
      if (width(f, size, cand) <= maxW || !cur) cur = cand;
      else {
        lines.push(cur);
        cur = p.text;
      }
    }
    if (cur) lines.push(cur);
    return lines;
  }

  // every way to break n pieces into 1..maxLines lines: the pieces each new line starts with
  function cuts(n, maxLines) {
    const out = [];
    const go = (from, left, cur) => {
      out.push(cur.slice());
      if (!left) return;
      for (let c = from + 1; c < n; c++) {
        cur.push(c);
        go(c, left - 1, cur);
        cur.pop();
      }
    };
    go(0, Math.max(maxLines - 1, 0), []);
    return out;
  }

  function linesOf(ps, way) {
    const lines = [];
    let from = 0;
    for (const to of [...way, ps.length]) {
      let l = "";
      ps.slice(from, to).forEach((p, i) => {
        if (i > 0 && p.space) l += " ";
        l += p.text;
      });
      lines.push(l);
      from = to;
    }
    return lines;
  }

  /**
   * The text on at most `maxLines` lines of `maxW`, as large as it fits (from `size` down to
   * `min`). Lines break where the text parts by itself (after a slash or a comma, before "&",
   * "feat.", "x", "(" or a dash), else as evenly as fits; at the smallest size what is left over
   * is cut with "…". Returns { lines, size }.
   */
  function fit(f, s, maxW, size, min, maxLines) {
    const ps = pieces(s);
    if (ps.length && ps.length <= 24 && maxLines <= 3) {
      const parts = ps.slice(1).some((p) => p.parts);
      const ways = cuts(ps.length, Math.max(maxLines, 1));
      let best = null;
      for (let sz = size; sz >= min; sz--) {
        for (const way of ways) {
          const lines = linesOf(ps, way);
          const ws = lines.map((l) => width(f, sz, l));
          if (ws.some((w) => w > maxW)) continue;
          const torn = parts ? way.filter((c) => !ps[c].parts).length : 0;
          const value = sz - 3 * torn;
          const widest = Math.max(0, ...ws);
          if (!best || value > best.value || (value === best.value && (lines.length < best.n || (lines.length === best.n && widest < best.widest)))) {
            best = { value, n: lines.length, widest, lines, size: sz };
          }
        }
      }
      if (best) return { lines: best.lines, size: best.size };
    } else {
      for (let sz = size; sz >= min; sz--) {
        const lines = wrap(f, sz, s, maxW);
        if (lines.length <= maxLines && lines.every((l) => width(f, sz, l) <= maxW)) return { lines, size: sz };
      }
    }
    const lines = wrap(f, min, s, maxW);
    const keep = Math.min(Math.max(maxLines - 1, 0), lines.length);
    const out = lines.slice(0, keep).map((l) => ellipsize(f, min, l, maxW));
    if (lines.length > keep) out.push(ellipsize(f, min, lines.slice(keep).join(" "), maxW));
    return { lines: out, size: min };
  }

  // ------------------------------------------------------------------ colours

  /** "#rrggbb" (or [r, g, b]) to [r, g, b]; null for nothing. */
  function rgb(c) {
    if (!c) return null;
    if (Array.isArray(c)) return c;
    const m = /^#?([0-9a-f]{6})$/i.exec(String(c).trim());
    if (!m) return null;
    const n = parseInt(m[1], 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  function css(c, alpha) {
    if (typeof c === "string") return c;
    return alpha === undefined ? `rgb(${c[0]},${c[1]},${c[2]})` : `rgba(${c[0]},${c[1]},${c[2]},${alpha})`;
  }

  const mod = (a, n) => ((a % n) + n) % n;

  function rgbToHsv(c) {
    const [r, g, b] = c.map((v) => v / 255);
    const max = Math.max(r, g, b);
    const d = max - Math.min(r, g, b);
    let h = 0;
    if (d !== 0) {
      if (max === r) h = mod((g - b) / d, 6) / 6;
      else if (max === g) h = ((b - r) / d + 2) / 6;
      else h = ((r - g) / d + 4) / 6;
    }
    return [h, max === 0 ? 0 : d / max, max];
  }

  function rgbToHls(c) {
    const [r, g, b] = c.map((v) => v / 255);
    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const l = (max + min) / 2;
    if (max === min) return [0, l, 0];
    const d = max - min;
    const s = l <= 0.5 ? d / (max + min) : d / (2 - max - min);
    return [rgbToHsv(c)[0], l, s];
  }

  function hlsToRgb(h, l, s) {
    if (s === 0) {
      const v = Math.round(l * 255);
      return [v, v, v];
    }
    const m2 = l <= 0.5 ? l * (1 + s) : l + s - l * s;
    const m1 = 2 * l - m2;
    const v = (hue) => {
      hue = mod(hue, 1);
      let x = m1;
      if (hue < 1 / 6) x = m1 + (m2 - m1) * hue * 6;
      else if (hue < 0.5) x = m2;
      else if (hue < 2 / 3) x = m1 + (m2 - m1) * (2 / 3 - hue) * 6;
      return Math.min(255, Math.max(0, Math.round(x * 255)));
    };
    return [v(h + 1 / 3), v(h), v(h - 1 / 3)];
  }

  const clamp = (v, a, b) => Math.min(b, Math.max(a, v));

  /** A colour light and strong enough for text on a dark ground. */
  function readable(c) {
    const [h, l, s] = rgbToHls(c);
    return hlsToRgb(h, clamp(l, 0.6, 0.72), clamp(s, 0.55, 0.9));
  }

  /** A colour fit to fill a field with. */
  function accentFill(c) {
    const [h, l, s] = rgbToHls(c);
    return hlsToRgb(h, clamp(l, 0.6, 0.74), clamp(s, 0.45, 0.8));
  }

  /** Every channel times f (0.3: a dark shade of the colour). */
  const shade = (c, f) => c.map((v) => Math.trunc(v * f));

  // ------------------------------------------------------------------ pictures

  function canvas(w = W, h = H) {
    const c = document.createElement("canvas");
    c.width = w;
    c.height = h;
    const ctx = c.getContext("2d");
    ctx.imageSmoothingQuality = "high";
    return c;
  }

  /** The slide's canvas: the first <canvas> of the page, made 320x240. */
  function slide() {
    let c = document.querySelector("canvas");
    if (!c) {
      c = document.createElement("canvas");
      document.body.appendChild(c);
    }
    c.width = W;
    c.height = H;
    const ctx = c.getContext("2d");
    ctx.imageSmoothingQuality = "high";
    ctx.clearRect(0, 0, W, H);
    return ctx;
  }

  /** A picture (a data: URL of the slide data, or a file beside the page); null when there is none. */
  function load(url) {
    if (!url) return Promise.resolve(null);
    return new Promise((ok) => {
      const i = new Image();
      i.onload = () => ok(i);
      i.onerror = () => ok(null);
      i.src = url;
    });
  }

  const sizeOf = (img) => [img.naturalWidth || img.width, img.naturalHeight || img.height];

  /** The picture filling w x h without distortion (cut in the middle), as a canvas. */
  function cover(img, w, h) {
    const [iw, ih] = sizeOf(img);
    const s = Math.max(w / iw, h / ih);
    const nw = Math.max(Math.round(iw * s), w);
    const nh = Math.max(Math.round(ih * s), h);
    const c = canvas(w, h);
    c.getContext("2d").drawImage(img, -Math.floor((nw - w) / 2), -Math.floor((nh - h) / 2), nw, nh);
    return c;
  }

  /** A blurred copy (sigma in pixels); the edges carry on outwards instead of fading to black. */
  function blur(src, sigma) {
    const [w, h] = sizeOf(src);
    const p = Math.ceil(sigma * 3);
    const big = canvas(w + 2 * p, h + 2 * p);
    const b = big.getContext("2d");
    b.drawImage(src, p, p);
    b.drawImage(src, 0, 0, w, 1, p, 0, w, p);
    b.drawImage(src, 0, h - 1, w, 1, p, p + h, w, p);
    b.drawImage(src, 0, 0, 1, h, 0, p, p, h);
    b.drawImage(src, w - 1, 0, 1, h, p + w, p, p, h);
    b.drawImage(src, 0, 0, 1, 1, 0, 0, p, p);
    b.drawImage(src, w - 1, 0, 1, 1, p + w, 0, p, p);
    b.drawImage(src, 0, h - 1, 1, 1, 0, p + h, p, p);
    b.drawImage(src, w - 1, h - 1, 1, 1, p + w, p + h, p, p);
    const out = canvas(w, h);
    const o = out.getContext("2d");
    o.filter = `blur(${sigma}px)`;
    o.drawImage(big, -p, -p);
    return out;
  }

  /** Changes every pixel of a canvas: f([r, g, b, a], x, y) gives the new one. */
  function pixels(c, f) {
    const ctx = c.getContext("2d");
    const d = ctx.getImageData(0, 0, c.width, c.height);
    const a = d.data;
    for (let i = 0, n = 0; i < a.length; i += 4, n++) {
      const v = f([a[i], a[i + 1], a[i + 2], a[i + 3]], n % c.width, Math.floor(n / c.width));
      a[i] = v[0];
      a[i + 1] = v[1];
      a[i + 2] = v[2];
      a[i + 3] = v[3] === undefined ? a[i + 3] : v[3];
    }
    ctx.putImageData(d, 0, 0);
    return c;
  }

  const byte = (v) => Math.min(255, Math.max(0, Math.round(v)));

  /** Every channel times f. */
  function brightness(c, f) {
    return pixels(c, (p) => [byte(p[0] * f), byte(p[1] * f), byte(p[2] * f)]);
  }

  /** Away from (f > 1) or towards (f < 1) the grey of each pixel. */
  function saturation(c, f) {
    return pixels(c, ([r, g, b]) => {
      const grey = 0.299 * r + 0.587 * g + 0.114 * b;
      return [byte(grey + (r - grey) * f), byte(grey + (g - grey) * f), byte(grey + (b - grey) * f)];
    });
  }

  /** A soft shadow of the path `shape` (drawn by shape(ctx)), blur as sigma, dy down. */
  function shadow(ctx, shape, sigma, dy, strength) {
    ctx.save();
    ctx.translate(-10000, 0);
    ctx.shadowColor = `rgba(0,0,0,${strength})`;
    ctx.shadowBlur = sigma * 2;
    ctx.shadowOffsetX = 10000;
    ctx.shadowOffsetY = dy;
    ctx.fillStyle = "#000";
    ctx.beginPath();
    shape(ctx);
    ctx.fill();
    ctx.restore();
  }

  /** The picture as a square tile with rounded corners, a soft shadow and, border > 0, a thin light ring (0..255). */
  function tile(ctx, img, x, y, size, radius, withShadow, border = 0) {
    const rr = (c) => c.roundRect(x, y, size, size, radius);
    if (withShadow) shadow(ctx, rr, 5, 3, 0.75);
    ctx.save();
    ctx.beginPath();
    rr(ctx);
    ctx.clip();
    ctx.drawImage(cover(img, size, size), x, y);
    ctx.restore();
    if (border > 0) {
      ctx.save();
      ctx.strokeStyle = `rgba(255,255,255,${border / 255})`;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.roundRect(x + 0.5, y + 0.5, size - 1, size - 1, Math.max(radius - 0.5, 0));
      ctx.stroke();
      ctx.restore();
    }
  }

  /** A logo cut to its visible part and made to fit max_w x max_h, as a canvas. */
  function fitLogo(img, maxW, maxH) {
    const [iw, ih] = sizeOf(img);
    const c = canvas(iw, ih);
    const x = c.getContext("2d");
    x.drawImage(img, 0, 0);
    const a = x.getImageData(0, 0, iw, ih).data;
    let [x0, y0, x1, y1] = [iw, ih, -1, -1];
    for (let yy = 0; yy < ih; yy++) {
      for (let xx = 0; xx < iw; xx++) {
        if (a[(yy * iw + xx) * 4 + 3] > 0) {
          if (xx < x0) x0 = xx;
          if (xx > x1) x1 = xx;
          if (yy < y0) y0 = yy;
          if (yy > y1) y1 = yy;
        }
      }
    }
    if (x1 < 0) [x0, y0, x1, y1] = [0, 0, iw - 1, ih - 1];
    const cw = x1 - x0 + 1;
    const ch = y1 - y0 + 1;
    const s = Math.min(maxW / cw, maxH / ch);
    const w = Math.max(Math.round(cw * s), 1);
    const h = Math.max(Math.round(ch * s), 1);
    const out = canvas(w, h);
    out.getContext("2d").drawImage(c, x0, y0, cw, ch, 0, 0, w, h);
    return out;
  }

  /** c1 at the top running to c2 at the bottom. */
  function gradient(ctx, c1, c2, x = 0, y = 0, w = W, h = H) {
    const g = ctx.createLinearGradient(0, y + 0.5, 0, y + h - 0.5);
    g.addColorStop(0, css(c1));
    g.addColorStop(1, css(c2));
    ctx.fillStyle = g;
    ctx.fillRect(x, y, w, h);
  }

  function rect(ctx, x, y, w, h, color, alpha) {
    ctx.fillStyle = css(color, alpha);
    ctx.fillRect(x, y, w, h);
  }

  function roundRect(ctx, x, y, w, h, r, color, alpha) {
    ctx.fillStyle = css(color, alpha);
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, r);
    ctx.fill();
  }

  /** An ellipse in the box (x0, y0)-(x1, y1). */
  function ellipse(ctx, x0, y0, x1, y1, color, alpha) {
    ctx.fillStyle = css(color, alpha);
    ctx.beginPath();
    ctx.ellipse((x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2, 0, 0, Math.PI * 2);
    ctx.fill();
  }

  /**
   * The icon `kind` of a notice (sms, phone, facebook, instagram, web, mail; the slide data has
   * them in `icons`) in the square at (x, y) of side `size`, in `color`. False when there is none.
   */
  async function icon(ctx, data, kind, x, y, size, color) {
    const url = data && data.icons && data.icons[kind];
    const img = await load(url);
    if (!img || size <= 0) return false;
    const c = canvas(size, size);
    const i = c.getContext("2d");
    i.drawImage(img, 0, 0, size, size);
    i.globalCompositeOperation = "source-in";
    i.fillStyle = css(color);
    i.fillRect(0, 0, size, size);
    ctx.drawImage(c, x, y);
    return true;
  }

  window.DF = {
    W, H, FONTS, font, fonts, width, text, centred, spacedWidth, spaced, ellipsize, wrap, fit,
    rgb, css, rgbToHsv, rgbToHls, hlsToRgb, readable, accentFill, shade,
    canvas, slide, load, cover, blur, pixels, brightness, saturation, shadow, tile, fitLogo,
    gradient, rect, roundRect, ellipse, icon,
  };
})();
