/**
 * Zero-external-dependency VT100 / xterm-256color / TrueColor client terminal state machine
 * for KuKu Remote (`docs/11` Section 6.3 & Section 6.4).
 *
 * Features:
 * - Streaming UTF-8 decoding (split multi-byte CJK / Emoji across chunks)
 * - Primary grid + 3,000-line scrollback + Alternate Screen (`?1049h` / `?1047h` / `?47h`)
 * - Synchronized output batching (`?2026h` / `?2026l`) for flicker-free Claude Code / Codex / Ink TUIs
 * - Bracketed Paste (`?2004h`), Application Cursor Keys (`?1h`), Cursor Visibility (`?25h`)
 * - 16-color, 256-color, and 24-bit TrueColor SGR (`38;2;r;g;b`, `48;2;r;g;b`)
 * - `CSI u` unambiguous key encoding (`Shift+Enter` -> `\x1b[13;2u`)
 * - Automatic OAuth `http://localhost:<port>/...` URL & `BEL` (`\x07`) detection
 */

export interface VtCellStyle {
  fg: string | null;
  bg: string | null;
  bold: boolean;
  dim: boolean;
  italic: boolean;
  underline: boolean;
  inverse: boolean;
}

export interface VtCell {
  ch: string;
  width: 0 | 1 | 2;
  style: VtCellStyle;
}

export interface VtStyledSpan {
  text: string;
  cols: number;
  style: VtCellStyle;
  isCursor?: boolean;
}

export interface VtShellMark {
  kind: "A" | "B" | "C" | "D";
  exitCode?: number;
}

export interface VtFeedEvents {
  bell: boolean;
  oscTitle: string | null;
  oscClipboard: string | null;
  oscCwd: string | null;
  shellMark: VtShellMark | null;
  detectedAuthUrl: string | null;
  detectedLocalhostPort: number | null;
}

const DEFAULT_STYLE: VtCellStyle = Object.freeze({
  fg: null,
  bg: null,
  bold: false,
  dim: false,
  italic: false,
  underline: false,
  inverse: false,
});

const ANSI_16_DARK: readonly string[] = [
  "#1e293b",
  "#ef4444",
  "#22c55e",
  "#eab308",
  "#3b82f6",
  "#a855f7",
  "#06b6d4",
  "#e2e8f0",
  "#64748b",
  "#f87171",
  "#4ade80",
  "#facc15",
  "#60a5fa",
  "#c084fc",
  "#22d3ee",
  "#f8fafc",
];

function ansi256ToCss(idx: number): string {
  const n = idx & 0xff;
  if (n < 16) return ANSI_16_DARK[n];
  if (n < 232) {
    const c = n - 16;
    const r = Math.floor(c / 36);
    const g = Math.floor((c % 36) / 6);
    const b = c % 6;
    const conv = (v: number) => (v === 0 ? 0 : 55 + v * 40);
    return `rgb(${conv(r)},${conv(g)},${conv(b)})`;
  }
  const gray = 8 + (n - 232) * 10;
  return `rgb(${gray},${gray},${gray})`;
}

export function unicodeCellWidth(cp: number): 1 | 2 {
  if (
    cp >= 0x1100 &&
    (cp <= 0x115f ||
      cp === 0x2329 ||
      cp === 0x232a ||
      (cp >= 0x2e80 && cp <= 0xa4cf && cp !== 0x303f) ||
      (cp >= 0xac00 && cp <= 0xd7a3) ||
      (cp >= 0xf900 && cp <= 0xfaff) ||
      (cp >= 0xfe10 && cp <= 0xfe19) ||
      (cp >= 0xfe30 && cp <= 0xfe6f) ||
      (cp >= 0xff00 && cp <= 0xff60) ||
      (cp >= 0xffe0 && cp <= 0xffe6) ||
      (cp >= 0x1f300 && cp <= 0x1faff) ||
      (cp >= 0x20000 && cp <= 0x3fffd))
  ) {
    return 2;
  }
  return 1;
}

function blankCell(style: VtCellStyle = DEFAULT_STYLE): VtCell {
  return { ch: " ", width: 1, style };
}

function blankRow(cols: number, style: VtCellStyle = DEFAULT_STYLE): VtCell[] {
  return Array.from({ length: cols }, () => blankCell(style));
}

function stylesEqual(a: VtCellStyle, b: VtCellStyle): boolean {
  return (
    a.fg === b.fg &&
    a.bg === b.bg &&
    a.bold === b.bold &&
    a.dim === b.dim &&
    a.italic === b.italic &&
    a.underline === b.underline &&
    a.inverse === b.inverse
  );
}

type ParserState = "ground" | "esc" | "csi" | "osc" | "osc_esc" | "dcs" | "dcs_esc";

export class VtClientEngine {
  public cols: number;
  public rows: number;
  public cursorRow = 0;
  public cursorCol = 0;
  public cursorVisible = true;
  public bracketedPaste = false;
  public appCursorKeys = false;
  public syncOutputActive = false;
  public oscTitle = "";
  public cwd = "";
  public lastExitCode: number | null = null;
  public onCwdChange?: (cwd: string) => void;
  public onShellMark?: (mark: VtShellMark) => void;

  private mouseMode1000 = false;
  private mouseMode1002 = false;
  private mouseMode1003 = false;
  private mouseSgr1006 = false;

  private primaryGrid: VtCell[][];
  private altGrid: VtCell[][];
  private scrollback: VtCell[][] = [];
  private readonly maxScrollback = 3000;
  private inAltScreen = false;
  private savedPrimaryCursor = { row: 0, col: 0, style: DEFAULT_STYLE };
  private savedCursor = { row: 0, col: 0, style: DEFAULT_STYLE };
  private scrollTop = 0;
  private scrollBottom: number;
  private currentStyle: VtCellStyle = DEFAULT_STYLE;
  private pendingWrap = false;

  private parserState: ParserState = "ground";
  private csiBuf = "";
  private oscBuf = "";
  private utf8Decoder = new TextDecoder("utf-8", { fatal: false });
  private recentPlainTail = "";

  constructor(cols = 100, rows = 30) {
    this.cols = Math.max(20, Math.min(400, cols));
    this.rows = Math.max(6, Math.min(200, rows));
    this.scrollBottom = this.rows - 1;
    this.primaryGrid = Array.from({ length: this.rows }, () => blankRow(this.cols));
    this.altGrid = Array.from({ length: this.rows }, () => blankRow(this.cols));
  }

  public resetAll(): void {
    this.primaryGrid = Array.from({ length: this.rows }, () => blankRow(this.cols));
    this.altGrid = Array.from({ length: this.rows }, () => blankRow(this.cols));
    this.scrollback = [];
    this.inAltScreen = false;
    this.cursorRow = 0;
    this.cursorCol = 0;
    this.cursorVisible = true;
    this.bracketedPaste = false;
    this.appCursorKeys = false;
    this.syncOutputActive = false;
    this.mouseMode1000 = false;
    this.mouseMode1002 = false;
    this.mouseMode1003 = false;
    this.mouseSgr1006 = false;
    this.cwd = "";
    this.lastExitCode = null;
    this.currentStyle = DEFAULT_STYLE;
    this.scrollTop = 0;
    this.scrollBottom = this.rows - 1;
    this.pendingWrap = false;
    this.parserState = "ground";
    this.csiBuf = "";
    this.oscBuf = "";
    this.utf8Decoder = new TextDecoder("utf-8", { fatal: false });
  }

  public resize(nextCols: number, nextRows: number): boolean {
    const c = Math.max(20, Math.min(400, nextCols | 0));
    const r = Math.max(6, Math.min(200, nextRows | 0));
    if (c === this.cols && r === this.rows) return false;

    const resizeGrid = (grid: VtCell[][]): VtCell[][] => {
      const next: VtCell[][] = Array.from({ length: r }, (_, ri) => {
        const nr = blankRow(c);
        if (ri < grid.length) {
          const oldRow = grid[ri];
          const lim = Math.min(c, oldRow.length);
          for (let ci = 0; ci < lim; ci++) {
            nr[ci] = oldRow[ci];
          }
          if (lim > 0 && nr[lim - 1].width === 2 && lim === c) {
            nr[lim - 1] = blankCell();
          }
        }
        return nr;
      });
      return next;
    };

    this.primaryGrid = resizeGrid(this.primaryGrid);
    this.altGrid = resizeGrid(this.altGrid);
    this.cols = c;
    this.rows = r;
    this.scrollTop = 0;
    this.scrollBottom = r - 1;
    this.cursorRow = Math.min(this.cursorRow, r - 1);
    this.cursorCol = Math.min(this.cursorCol, c - 1);
    this.pendingWrap = false;
    return true;
  }

  public feedBase64(b64: string): VtFeedEvents {
    if (!b64) {
      return {
        bell: false,
        oscTitle: null,
        oscClipboard: null,
        oscCwd: null,
        shellMark: null,
        detectedAuthUrl: null,
        detectedLocalhostPort: null,
      };
    }
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) {
      bytes[i] = bin.charCodeAt(i);
    }
    return this.feedBytes(bytes);
  }

  public feedBytes(bytes: Uint8Array): VtFeedEvents {
    const text = this.utf8Decoder.decode(bytes, { stream: true });
    return this.feedText(text);
  }

  public feedText(text: string): VtFeedEvents {
    const events: VtFeedEvents = {
      bell: false,
      oscTitle: null,
      oscClipboard: null,
      oscCwd: null,
      shellMark: null,
      detectedAuthUrl: null,
      detectedLocalhostPort: null,
    };
    if (!text) return events;

    let plainChunk = "";
    for (let i = 0; i < text.length; i++) {
      const code = text.charCodeAt(i);
      const ch = text[i];

      switch (this.parserState) {
        case "ground": {
          if (code === 0x1b) {
            this.parserState = "esc";
          } else if (code === 0x07) {
            events.bell = true;
          } else if (code === 0x08) {
            this.pendingWrap = false;
            if (this.cursorCol > 0) this.cursorCol--;
          } else if (code === 0x09) {
            this.pendingWrap = false;
            this.cursorCol = Math.min(this.cols - 1, (Math.floor(this.cursorCol / 8) + 1) * 8);
          } else if (code === 0x0a || code === 0x0b || code === 0x0c) {
            this.pendingWrap = false;
            this.lineFeed();
            plainChunk += "\n";
          } else if (code === 0x0d) {
            this.pendingWrap = false;
            this.cursorCol = 0;
          } else if (code >= 0x20 && code !== 0x7f) {
            const cp = text.codePointAt(i) ?? code;
            let glyph = ch;
            if (cp > 0xffff) {
              glyph = String.fromCodePoint(cp);
              i++;
            }
            this.putChar(glyph, unicodeCellWidth(cp));
            plainChunk += glyph;
          }
          break;
        }
        case "esc": {
          if (ch === "[") {
            this.csiBuf = "";
            this.parserState = "csi";
          } else if (ch === "]") {
            this.oscBuf = "";
            this.parserState = "osc";
          } else if (ch === "P" || ch === "_" || ch === "^" || ch === "X") {
            this.parserState = "dcs";
          } else if (ch === "7") {
            this.savedCursor = {
              row: this.cursorRow,
              col: this.cursorCol,
              style: { ...this.currentStyle },
            };
            this.parserState = "ground";
          } else if (ch === "8") {
            this.cursorRow = Math.min(this.rows - 1, this.savedCursor.row);
            this.cursorCol = Math.min(this.cols - 1, this.savedCursor.col);
            this.currentStyle = { ...this.savedCursor.style };
            this.pendingWrap = false;
            this.parserState = "ground";
          } else if (ch === "M") {
            this.reverseIndex();
            this.parserState = "ground";
          } else if (ch === "D") {
            this.lineFeed();
            this.parserState = "ground";
          } else if (ch === "E") {
            this.cursorCol = 0;
            this.lineFeed();
            this.parserState = "ground";
          } else if (ch === "c") {
            this.resetAll();
          } else if (ch === "(" || ch === ")" || ch === "*" || ch === "+" || ch === "#") {
            // Skip next designator byte cleanly
            i++;
            this.parserState = "ground";
          } else {
            this.parserState = "ground";
          }
          break;
        }
        case "csi": {
          if (code >= 0x40 && code <= 0x7e) {
            this.handleCsi(this.csiBuf, ch);
            this.csiBuf = "";
            this.parserState = "ground";
          } else if (code === 0x1b) {
            this.csiBuf = "";
            this.parserState = "esc";
          } else if (this.csiBuf.length < 256) {
            this.csiBuf += ch;
          } else {
            this.csiBuf = "";
            this.parserState = "ground";
          }
          break;
        }
        case "osc": {
          if (code === 0x07) {
            this.handleOsc(this.oscBuf, events);
            this.oscBuf = "";
            this.parserState = "ground";
          } else if (code === 0x1b) {
            this.parserState = "osc_esc";
          } else if (this.oscBuf.length < 8192) {
            this.oscBuf += ch;
          }
          break;
        }
        case "osc_esc": {
          if (ch === "\\") {
            this.handleOsc(this.oscBuf, events);
          }
          this.oscBuf = "";
          this.parserState = "ground";
          break;
        }
        case "dcs": {
          if (code === 0x07) {
            this.parserState = "ground";
          } else if (code === 0x1b) {
            this.parserState = "dcs_esc";
          }
          break;
        }
        case "dcs_esc": {
          this.parserState = ch === "\\" ? "ground" : "dcs";
          break;
        }
      }
    }

    if (plainChunk) {
      this.recentPlainTail = (this.recentPlainTail + plainChunk).slice(-2048);
      const localhostMatch =
        /http:\/\/(?:localhost|127\.0\.0\.1):(\d{4,5})(?:\/[^\s"'<>]*)?/i.exec(
          this.recentPlainTail
        );
      if (localhostMatch) {
        const port = Number(localhostMatch[1]);
        if (port >= 1024 && port <= 65535) {
          events.detectedLocalhostPort = port;
        }
      }
      const authUrlMatch =
        /https:\/\/[^\s"'<>]*(?:oauth|authorize|login|device|auth|claude\.ai|openai\.com|google\.com\/o\/oauth2|github\.com\/login)[^\s"'<>]*/i.exec(
          plainChunk
        );
      if (authUrlMatch) {
        events.detectedAuthUrl = authUrlMatch[0];
      }
    }

    return events;
  }

  private activeGrid(): VtCell[][] {
    return this.inAltScreen ? this.altGrid : this.primaryGrid;
  }

  private putChar(ch: string, width: 1 | 2): void {
    const grid = this.activeGrid();
    if (this.pendingWrap || this.cursorCol + width > this.cols) {
      this.cursorCol = 0;
      this.lineFeed();
      this.pendingWrap = false;
    }

    const row = grid[this.cursorRow];
    if (!row) return;

    // Clear split wide characters when overwriting
    if (row[this.cursorCol]?.width === 0 && this.cursorCol > 0) {
      row[this.cursorCol - 1] = blankCell();
    }
    if (row[this.cursorCol]?.width === 2 && this.cursorCol + 1 < this.cols) {
      row[this.cursorCol + 1] = blankCell();
    }
    if (width === 2 && this.cursorCol + 1 < this.cols) {
      if (row[this.cursorCol + 1]?.width === 2 && this.cursorCol + 2 < this.cols) {
        row[this.cursorCol + 2] = blankCell();
      }
    }

    const cellStyle = { ...this.currentStyle };
    row[this.cursorCol] = { ch, width, style: cellStyle };
    if (width === 2 && this.cursorCol + 1 < this.cols) {
      row[this.cursorCol + 1] = { ch: "", width: 0, style: cellStyle };
    }

    if (this.cursorCol + width >= this.cols) {
      this.cursorCol = this.cols - 1;
      this.pendingWrap = true;
    } else {
      this.cursorCol += width;
    }
  }

  private lineFeed(): void {
    if (this.cursorRow === this.scrollBottom) {
      this.scrollUpRegion(1);
    } else if (this.cursorRow + 1 < this.rows) {
      this.cursorRow++;
    }
  }

  private reverseIndex(): void {
    if (this.cursorRow === this.scrollTop) {
      this.scrollDownRegion(1);
    } else if (this.cursorRow > 0) {
      this.cursorRow--;
    }
  }

  private scrollUpRegion(count: number): void {
    const grid = this.activeGrid();
    const n = Math.min(count, this.scrollBottom - this.scrollTop + 1);
    for (let i = 0; i < n; i++) {
      const removed = grid.splice(this.scrollTop, 1)[0];
      if (!this.inAltScreen && this.scrollTop === 0 && removed) {
        this.scrollback.push(removed);
        if (this.scrollback.length > this.maxScrollback) {
          this.scrollback.shift();
        }
      }
      grid.splice(this.scrollBottom, 0, blankRow(this.cols, this.eraseStyle()));
    }
  }

  private scrollDownRegion(count: number): void {
    const grid = this.activeGrid();
    const n = Math.min(count, this.scrollBottom - this.scrollTop + 1);
    for (let i = 0; i < n; i++) {
      grid.splice(this.scrollBottom, 1);
      grid.splice(this.scrollTop, 0, blankRow(this.cols, this.eraseStyle()));
    }
  }

  private eraseStyle(): VtCellStyle {
    return this.currentStyle.bg
      ? { ...DEFAULT_STYLE, bg: this.currentStyle.bg }
      : DEFAULT_STYLE;
  }

  private handleOsc(raw: string, events: VtFeedEvents): void {
    const semi = raw.indexOf(";");
    if (semi < 0) return;
    const code = raw.slice(0, semi).trim();
    const body = raw.slice(semi + 1);
    if (code === "0" || code === "2") {
      const clean = body.slice(0, 160);
      this.oscTitle = clean;
      events.oscTitle = clean;
    } else if (code === "7") {
      // OSC 7: `file://hostname/path/to/cwd`
      const trimmed = body.trim();
      let parsedPath = trimmed;
      if (trimmed.toLowerCase().startsWith("file://")) {
        const afterScheme = trimmed.slice(7);
        const slashIdx = afterScheme.indexOf("/");
        parsedPath = slashIdx >= 0 ? afterScheme.slice(slashIdx) : "/";
      }
      try {
        parsedPath = decodeURIComponent(parsedPath);
      } catch {
        // Keep raw path if percent-encoding is malformed
      }
      if (parsedPath) {
        this.cwd = parsedPath.slice(0, 512);
        events.oscCwd = this.cwd;
        this.onCwdChange?.(this.cwd);
      }
    } else if (code === "133") {
      // OSC 133: FinalTerm / Shell Integration marks (`A`, `B`, `C`, `D;<exit>`)
      const parts = body.split(";");
      const kindRaw = (parts[0] ?? "").trim();
      if (kindRaw === "A" || kindRaw === "B" || kindRaw === "C" || kindRaw === "D") {
        const mark: VtShellMark = { kind: kindRaw };
        if (kindRaw === "D" && parts.length >= 2 && parts[1].trim() !== "") {
          const parsedExit = Number.parseInt(parts[1].trim(), 10);
          if (Number.isFinite(parsedExit)) {
            mark.exitCode = parsedExit;
            this.lastExitCode = parsedExit;
          }
        }
        events.shellMark = mark;
        this.onShellMark?.(mark);
      }
    } else if (code === "52") {
      const semi2 = body.indexOf(";");
      const b64 = semi2 >= 0 ? body.slice(semi2 + 1).trim() : body.trim();
      if (b64 && b64 !== "?" && b64.length <= 131072) {
        try {
          const bin = atob(b64);
          const arr = new Uint8Array(bin.length);
          for (let i = 0; i < bin.length; i++) arr[i] = bin.charCodeAt(i);
          events.oscClipboard = new TextDecoder().decode(arr);
        } catch {
          // ignore malformed OSC 52
        }
      }
    }
  }

  private handleCsi(rawParams: string, finalCh: string): void {
    const isPrivate = rawParams.startsWith("?");
    const clean = isPrivate
      ? rawParams.slice(1)
      : rawParams.startsWith(">") || rawParams.startsWith("<") || rawParams.startsWith("=")
      ? rawParams.slice(1)
      : rawParams;
    if (rawParams.startsWith(">") || rawParams.startsWith("<") || rawParams.startsWith("=")) {
      // Ignore kitty/modifyOtherKeys mode queries/pushes cleanly
      return;
    }
    const parts = clean.length
      ? clean.split(";").map((s) => {
          const sub = s.split(":")[0];
          const n = parseInt(sub, 10);
          return Number.isFinite(n) ? n : 0;
        })
      : [];
    const p0 = (def: number) => (parts[0] && parts[0] > 0 ? parts[0] : def);
    const p1 = (def: number) => (parts[1] && parts[1] > 0 ? parts[1] : def);
    const grid = this.activeGrid();

    if (isPrivate) {
      const enable = finalCh === "h";
      if (finalCh !== "h" && finalCh !== "l") return;
      for (const mode of parts) {
        if (mode === 1) {
          this.appCursorKeys = enable;
        } else if (mode === 25) {
          this.cursorVisible = enable;
        } else if (mode === 1000) {
          this.mouseMode1000 = enable;
        } else if (mode === 1002) {
          this.mouseMode1002 = enable;
        } else if (mode === 1003) {
          this.mouseMode1003 = enable;
        } else if (mode === 1006) {
          this.mouseSgr1006 = enable;
        } else if (mode === 2004) {
          this.bracketedPaste = enable;
        } else if (mode === 2026) {
          this.syncOutputActive = enable;
        } else if (mode === 1049 || mode === 1047 || mode === 47) {
          if (enable && !this.inAltScreen) {
            this.savedPrimaryCursor = {
              row: this.cursorRow,
              col: this.cursorCol,
              style: { ...this.currentStyle },
            };
            this.altGrid = Array.from({ length: this.rows }, () => blankRow(this.cols));
            this.inAltScreen = true;
            this.cursorRow = 0;
            this.cursorCol = 0;
            this.scrollTop = 0;
            this.scrollBottom = this.rows - 1;
            this.pendingWrap = false;
          } else if (!enable && this.inAltScreen) {
            this.inAltScreen = false;
            this.cursorRow = Math.min(this.rows - 1, this.savedPrimaryCursor.row);
            this.cursorCol = Math.min(this.cols - 1, this.savedPrimaryCursor.col);
            this.currentStyle = { ...this.savedPrimaryCursor.style };
            this.scrollTop = 0;
            this.scrollBottom = this.rows - 1;
            this.pendingWrap = false;
          }
        }
      }
      return;
    }

    switch (finalCh) {
      case "A":
        this.pendingWrap = false;
        this.cursorRow = Math.max(0, this.cursorRow - p0(1));
        break;
      case "B":
        this.pendingWrap = false;
        this.cursorRow = Math.min(this.rows - 1, this.cursorRow + p0(1));
        break;
      case "C":
        this.pendingWrap = false;
        this.cursorCol = Math.min(this.cols - 1, this.cursorCol + p0(1));
        break;
      case "D":
        this.pendingWrap = false;
        this.cursorCol = Math.max(0, this.cursorCol - p0(1));
        break;
      case "E":
        this.pendingWrap = false;
        this.cursorCol = 0;
        this.cursorRow = Math.min(this.rows - 1, this.cursorRow + p0(1));
        break;
      case "F":
        this.pendingWrap = false;
        this.cursorCol = 0;
        this.cursorRow = Math.max(0, this.cursorRow - p0(1));
        break;
      case "G":
      case "`":
        this.pendingWrap = false;
        this.cursorCol = Math.min(this.cols - 1, Math.max(0, p0(1) - 1));
        break;
      case "d":
        this.pendingWrap = false;
        this.cursorRow = Math.min(this.rows - 1, Math.max(0, p0(1) - 1));
        break;
      case "H":
      case "f":
        this.pendingWrap = false;
        this.cursorRow = Math.min(this.rows - 1, Math.max(0, p0(1) - 1));
        this.cursorCol = Math.min(this.cols - 1, Math.max(0, p1(1) - 1));
        break;
      case "J": {
        this.pendingWrap = false;
        const mode = parts[0] ?? 0;
        const es = this.eraseStyle();
        if (mode === 2 || mode === 3) {
          for (let r = 0; r < this.rows; r++) {
            grid[r] = blankRow(this.cols, es);
          }
          if (mode === 3 && !this.inAltScreen) {
            this.scrollback = [];
          }
        } else if (mode === 0) {
          const curRow = grid[this.cursorRow];
          if (curRow) {
            for (let c = this.cursorCol; c < this.cols; c++) curRow[c] = blankCell(es);
          }
          for (let r = this.cursorRow + 1; r < this.rows; r++) {
            grid[r] = blankRow(this.cols, es);
          }
        } else if (mode === 1) {
          for (let r = 0; r < this.cursorRow; r++) {
            grid[r] = blankRow(this.cols, es);
          }
          const curRow = grid[this.cursorRow];
          if (curRow) {
            for (let c = 0; c <= this.cursorCol && c < this.cols; c++) curRow[c] = blankCell(es);
          }
        }
        break;
      }
      case "K": {
        this.pendingWrap = false;
        const mode = parts[0] ?? 0;
        const row = grid[this.cursorRow];
        const es = this.eraseStyle();
        if (row) {
          if (mode === 0) {
            for (let c = this.cursorCol; c < this.cols; c++) row[c] = blankCell(es);
          } else if (mode === 1) {
            for (let c = 0; c <= this.cursorCol && c < this.cols; c++) row[c] = blankCell(es);
          } else if (mode === 2) {
            for (let c = 0; c < this.cols; c++) row[c] = blankCell(es);
          }
        }
        break;
      }
      case "L": {
        this.pendingWrap = false;
        if (this.cursorRow >= this.scrollTop && this.cursorRow <= this.scrollBottom) {
          const n = Math.min(p0(1), this.scrollBottom - this.cursorRow + 1);
          const es = this.eraseStyle();
          for (let i = 0; i < n; i++) {
            grid.splice(this.scrollBottom, 1);
            grid.splice(this.cursorRow, 0, blankRow(this.cols, es));
          }
        }
        break;
      }
      case "M": {
        this.pendingWrap = false;
        if (this.cursorRow >= this.scrollTop && this.cursorRow <= this.scrollBottom) {
          const n = Math.min(p0(1), this.scrollBottom - this.cursorRow + 1);
          const es = this.eraseStyle();
          for (let i = 0; i < n; i++) {
            grid.splice(this.cursorRow, 1);
            grid.splice(this.scrollBottom, 0, blankRow(this.cols, es));
          }
        }
        break;
      }
      case "P": {
        this.pendingWrap = false;
        const row = grid[this.cursorRow];
        if (row) {
          const n = Math.min(p0(1), this.cols - this.cursorCol);
          const es = this.eraseStyle();
          row.splice(this.cursorCol, n);
          while (row.length < this.cols) row.push(blankCell(es));
        }
        break;
      }
      case "@": {
        this.pendingWrap = false;
        const row = grid[this.cursorRow];
        if (row) {
          const n = Math.min(p0(1), this.cols - this.cursorCol);
          const es = this.eraseStyle();
          for (let i = 0; i < n; i++) row.splice(this.cursorCol, 0, blankCell(es));
          row.length = this.cols;
        }
        break;
      }
      case "X": {
        this.pendingWrap = false;
        const row = grid[this.cursorRow];
        if (row) {
          const end = Math.min(this.cols, this.cursorCol + p0(1));
          const es = this.eraseStyle();
          for (let c = this.cursorCol; c < end; c++) row[c] = blankCell(es);
        }
        break;
      }
      case "S":
        this.scrollUpRegion(p0(1));
        break;
      case "T":
        this.scrollDownRegion(p0(1));
        break;
      case "r": {
        const top = Math.max(0, p0(1) - 1);
        const bot = Math.min(this.rows - 1, (parts[1] && parts[1] > 0 ? parts[1] : this.rows) - 1);
        if (top < bot) {
          this.scrollTop = top;
          this.scrollBottom = bot;
          this.cursorRow = 0;
          this.cursorCol = 0;
          this.pendingWrap = false;
        }
        break;
      }
      case "s":
        this.savedCursor = {
          row: this.cursorRow,
          col: this.cursorCol,
          style: { ...this.currentStyle },
        };
        break;
      case "u":
        this.cursorRow = Math.min(this.rows - 1, this.savedCursor.row);
        this.cursorCol = Math.min(this.cols - 1, this.savedCursor.col);
        this.currentStyle = { ...this.savedCursor.style };
        this.pendingWrap = false;
        break;
      case "m":
        this.applySgr(parts.length ? parts : [0]);
        break;
    }
  }

  private applySgr(codes: number[]): void {
    const next: VtCellStyle = { ...this.currentStyle };
    let i = 0;
    while (i < codes.length) {
      const c = codes[i];
      if (c === 0) {
        Object.assign(next, DEFAULT_STYLE);
      } else if (c === 1) {
        next.bold = true;
      } else if (c === 2) {
        next.dim = true;
      } else if (c === 3) {
        next.italic = true;
      } else if (c === 4) {
        next.underline = true;
      } else if (c === 7) {
        next.inverse = true;
      } else if (c === 22) {
        next.bold = false;
        next.dim = false;
      } else if (c === 23) {
        next.italic = false;
      } else if (c === 24) {
        next.underline = false;
      } else if (c === 27) {
        next.inverse = false;
      } else if (c >= 30 && c <= 37) {
        next.fg = ANSI_16_DARK[c - 30];
      } else if (c === 39) {
        next.fg = null;
      } else if (c >= 40 && c <= 47) {
        next.bg = ANSI_16_DARK[c - 40];
      } else if (c === 49) {
        next.bg = null;
      } else if (c >= 90 && c <= 97) {
        next.fg = ANSI_16_DARK[8 + (c - 90)];
      } else if (c >= 100 && c <= 107) {
        next.bg = ANSI_16_DARK[8 + (c - 100)];
      } else if (c === 38 || c === 48) {
        const isFg = c === 38;
        const mode = codes[i + 1];
        if (mode === 5 && i + 2 < codes.length) {
          const css = ansi256ToCss(codes[i + 2]);
          if (isFg) next.fg = css;
          else next.bg = css;
          i += 2;
        } else if (mode === 2 && i + 4 < codes.length) {
          const r = codes[i + 2] & 0xff;
          const g = codes[i + 3] & 0xff;
          const b = codes[i + 4] & 0xff;
          const css = `rgb(${r},${g},${b})`;
          if (isFg) next.fg = css;
          else next.bg = css;
          i += 4;
        }
      }
      i++;
    }
    this.currentStyle = next;
  }

  public isAlternateScreen(): boolean {
    return this.inAltScreen;
  }

  public isMouseTrackingEnabled(): boolean {
    return this.mouseMode1000 || this.mouseMode1002 || this.mouseMode1003;
  }

  public isBracketedPasteEnabled(): boolean {
    return this.bracketedPaste;
  }

  public encodeMouseEvent(
    button: number,
    col1Based: number,
    row1Based: number,
    pressed: boolean,
    wheel?: "up" | "down"
  ): string | null {
    if (!this.isMouseTrackingEnabled()) return null;
    const col = Math.max(1, Math.min(this.cols, col1Based | 0));
    const row = Math.max(1, Math.min(this.rows, row1Based | 0));
    let cb: number;
    let isPress = pressed;
    if (wheel === "up") {
      cb = 64;
      isPress = true;
    } else if (wheel === "down") {
      cb = 65;
      isPress = true;
    } else {
      cb = button === 1 ? 1 : button === 2 ? 2 : 0;
    }
    if (this.mouseSgr1006) {
      return `\x1b[<${cb};${col};${row}${isPress ? "M" : "m"}`;
    }
    const x10Btn = !isPress && !wheel ? 3 : cb;
    return `\x1b[M${String.fromCharCode(
      32 + x10Btn,
      32 + Math.min(223, col),
      32 + Math.min(223, row)
    )}`;
  }

  public scrollbackLength(): number {
    return this.inAltScreen ? 0 : this.scrollback.length;
  }

  /**
   * Renders visible rows (`scrollOffset` = 0 means live bottom, `> 0` scrolls up into scrollback)
   * into coalesced styled spans for fast React / DOM rendering.
   */
  public getViewportSpans(scrollOffset = 0, showCursor = true): VtStyledSpan[][] {
    const grid = this.activeGrid();
    const sbLen = this.inAltScreen ? 0 : this.scrollback.length;
    const clampedOffset = Math.max(0, Math.min(sbLen, scrollOffset | 0));
    const totalRows = sbLen + grid.length;
    const startIdx = Math.max(0, totalRows - this.rows - clampedOffset);

    const out: VtStyledSpan[][] = [];
    for (let r = 0; r < this.rows; r++) {
      const absIdx = startIdx + r;
      const row =
        absIdx < sbLen
          ? this.scrollback[absIdx]
          : grid[absIdx - sbLen] ?? blankRow(this.cols);
      const isLiveRow = absIdx >= sbLen && absIdx - sbLen === this.cursorRow;
      const cursorColOnRow =
        showCursor && this.cursorVisible && clampedOffset === 0 && isLiveRow
          ? this.cursorCol
          : -1;

      const spans: VtStyledSpan[] = [];
      for (let c = 0; c < row.length; c++) {
        const cell = row[c];
        if (cell.width === 0) continue;
        const isCur = c === cursorColOnRow;
        const prev = spans[spans.length - 1];
        if (prev && !prev.isCursor && !isCur && stylesEqual(prev.style, cell.style)) {
          prev.text += cell.ch;
          prev.cols += cell.width;
        } else {
          spans.push({
            text: cell.ch,
            cols: cell.width,
            style: cell.style,
            isCursor: isCur,
          });
        }
      }
      out.push(spans);
    }
    return out;
  }

  public exportPlainText(maxLines = 200): string {
    const grid = this.activeGrid();
    const combined = this.inAltScreen ? grid : [...this.scrollback.slice(-maxLines), ...grid];
    return combined
      .slice(-maxLines)
      .map((row) =>
        row
          .filter((c) => c.width > 0)
          .map((c) => c.ch)
          .join("")
          .replace(/\s+$/, "")
      )
      .join("\n")
      .trimEnd();
  }

  public encodePastePayload(rawText: string): string {
    if (!rawText) return "";
    // Strip embedded bracketed-paste end markers to block paste injection
    const safe = rawText.split("\x1b[201~").join("").split("\x1b[200~").join("");
    if (this.bracketedPaste) {
      return `\x1b[200~${safe}\x1b[201~`;
    }
    return safe.replace(/\r?\n/g, "\r");
  }
}

/**
 * Translates a browser `KeyboardEvent` into exact terminal wire bytes, including `CSI u`
 * unambiguous `Shift+Enter` (`\x1b[13;2u`) for Claude Code / Codex / Gemini CLI multi-line input!
 */
export function encodeTerminalKeyEvent(
  e: {
    key: string;
    code?: string;
    ctrlKey: boolean;
    altKey: boolean;
    shiftKey: boolean;
    metaKey: boolean;
  },
  appCursorKeys: boolean
): string | null {
  // Reserve Cmd+C/V, Ctrl+Shift+C/V, and plain Ctrl+V (without Alt) for clipboard shortcuts
  // so WebView2 / WebKitGTK fires native `onPaste` (supporting both text and image paste!).
  // Use Ctrl+Alt+V if literal SYN (\x16) is ever needed.
  if (e.metaKey) return null;
  if (e.ctrlKey && e.shiftKey && (e.key === "C" || e.key === "V" || e.key === "c" || e.key === "v")) {
    return null;
  }
  if (e.ctrlKey && !e.altKey && !e.shiftKey && (e.key === "v" || e.key === "V")) {
    return null;
  }
  if (e.ctrlKey && e.altKey && !e.shiftKey && (e.key === "v" || e.key === "V")) {
    return "\x16";
  }

  if (e.key === "Enter") {
    if (e.shiftKey && !e.ctrlKey && !e.altKey) {
      return "\x1b[13;2u";
    }
    if (e.ctrlKey && !e.altKey) {
      return "\x1b[13;5u";
    }
    if (e.altKey) {
      return "\x1b\r";
    }
    return "\r";
  }

  if (e.key === "Tab") {
    return e.shiftKey ? "\x1b[Z" : "\t";
  }
  if (e.key === "Backspace") {
    return e.altKey ? "\x1b\x7f" : "\x7f";
  }
  if (e.key === "Escape") {
    return "\x1b";
  }

  const modParam =
    1 + (e.shiftKey ? 1 : 0) + (e.altKey ? 2 : 0) + (e.ctrlKey ? 4 : 0);

  const arrowMap: Record<string, string> = {
    ArrowUp: "A",
    ArrowDown: "B",
    ArrowRight: "C",
    ArrowLeft: "D",
  };
  if (arrowMap[e.key]) {
    const ch = arrowMap[e.key];
    if (modParam > 1) return `\x1b[1;${modParam}${ch}`;
    return appCursorKeys ? `\x1bO${ch}` : `\x1b[${ch}`;
  }

  if (e.key === "Home") {
    return modParam > 1 ? `\x1b[1;${modParam}H` : appCursorKeys ? "\x1bOH" : "\x1b[H";
  }
  if (e.key === "End") {
    return modParam > 1 ? `\x1b[1;${modParam}F` : appCursorKeys ? "\x1bOF" : "\x1b[F";
  }
  if (e.key === "Delete") {
    return modParam > 1 ? `\x1b[3;${modParam}~` : "\x1b[3~";
  }
  if (e.key === "Insert") {
    return "\x1b[2~";
  }
  if (e.key === "PageUp") {
    return modParam > 1 ? `\x1b[5;${modParam}~` : "\x1b[5~";
  }
  if (e.key === "PageDown") {
    return modParam > 1 ? `\x1b[6;${modParam}~` : "\x1b[6~";
  }

  // Standard xterm F1–F12 function keys (essential for htop / btop / mc / tmux)
  const fnKeyMap: Record<string, [string, string]> = {
    F1: ["\x1bOP", "1;P"],
    F2: ["\x1bOQ", "1;Q"],
    F3: ["\x1bOR", "1;R"],
    F4: ["\x1bOS", "1;S"],
    F5: ["\x1b[15~", "15;~"],
    F6: ["\x1b[17~", "17;~"],
    F7: ["\x1b[18~", "18;~"],
    F8: ["\x1b[19~", "19;~"],
    F9: ["\x1b[20~", "20;~"],
    F10: ["\x1b[21~", "21;~"],
    F11: ["\x1b[23~", "23;~"],
    F12: ["\x1b[24~", "24;~"],
  };
  if (fnKeyMap[e.key]) {
    const [base, modSpec] = fnKeyMap[e.key];
    if (modParam <= 1) return base;
    const [prefix, suffix] = modSpec.split(";");
    return `\x1b[${prefix};${modParam}${suffix}`;
  }

  // Ctrl + A..Z / [ \ ] ^ _
  if (e.ctrlKey && !e.altKey && e.key.length === 1) {
    const upper = e.key.toUpperCase().charCodeAt(0);
    if (upper >= 65 && upper <= 90) {
      return String.fromCharCode(upper - 64);
    }
    if (e.key === "[" || e.key === "3") return "\x1b";
    if (e.key === "\\") return "\x1c";
    if (e.key === "]") return "\x1d";
    if (e.key === "^" || e.key === "6") return "\x1e";
    if (e.key === "_" || e.key === "/") return "\x1f";
  }

  if (e.key.length === 1 && !e.ctrlKey) {
    return e.altKey ? `\x1b${e.key}` : e.key;
  }

  return null;
}
