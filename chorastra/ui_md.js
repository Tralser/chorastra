(function (root) {
  "use strict";
  const mdText = (key, values) => globalThis.chorastraLocale?.text(key, values) ?? key;

  var MAX_PROF = 8; // Nesting limit for lists and quotes
  var RE_LANG = /^[\w+#.-]{0,20}$/;
  var RE_PUNCT = /^[!"#$%&'()*+,\-./:;<=>?@\[\\\]^_`{|}~]$/;
  var RE_WORD = /[\p{L}\p{N}_]/u;
  var RE_WS = /\s/;
  var RE_HDR = /^ {0,3}(#{1,6})[ \t]+(.*)$/;
  var RE_HR = /^ {0,3}([-*_])\1{2,}[ \t]*$/;
  var RE_EDIT = /^<{5,9} ?SEARCH>*[ \t]*$/, RE_EDIT_MID = /^={5,9}[ \t]*$/, RE_EDIT_END = /^>{5,9} ?REPLACE/;
  var RE_FENCE = /^ {0,3}(`{3,}|~{3,})(.*)$/;
  var RE_FENCE_FIN = /^ {0,3}(`{3,}|~{3,})[ \t]*$/;
  var RE_QUOTE = /^ {0,3}> ?(.*)$/;
  var RE_UL = /^([ \t]*)([-*+])(?:[ \t]+(.*)|)$/;
  var RE_OL = /^([ \t]*)(\d{1,9})([.)])(?:[ \t]+(.*)|)$/;
  var RE_CHECK = /^\[([ xX])\](?:[ \t]+(.*)|)$/;
  var RE_SEP = /^:?-+:?$/;

  function isWs(c) {
    return !c || RE_WS.test(c);
  }

  function isPunct(c) {
    return !!c && RE_PUNCT.test(c);
  }

  function isWord(c) {
    return !!c && RE_WORD.test(c);
  }

  // Check that the link only uses http:, https:, or mailto:
  function safeHref(raw) {
    if (typeof raw !== "string") return "";
    var s = raw.trim();
    if (!s) return "";
    var norm = s.replace(/[\s\x00-\x1f]+/g, "").toLowerCase();
    if (
      (norm.indexOf("http:") === 0 ||
        norm.indexOf("https:") === 0 ||
        norm.indexOf("mailto:") === 0) &&
      /^(https?:|mailto:)/i.test(s)
    ) {
      return s;
    }
    return "";
  }

  function unescapeAscii(str) {
    var out = "";
    for (var i = 0; i < str.length; i++) {
      if (str[i] === "\\" && i + 1 < str.length && RE_PUNCT.test(str[i + 1])) {
        out += str[i + 1];
        i++;
      } else {
        out += str[i];
      }
    }
    return out;
  }

  function flattenText(nodes) {
    var s = "";
    for (var i = 0; i < nodes.length; i++) {
      var n = nodes[i];
      if (n.t === "text" || n.t === "code" || n.t === "mark") s += n.v;
      else if (n.t === "br") s += " ";
      else if (n.t === "delim") s += n.ch.repeat(n.len);
      else if (n.c) s += flattenText(n.c);
    }
    return s;
  }

  function flattenListText(head) {
    var s = "";
    for (var cur = head; cur; cur = cur.next) {
      if (cur.t === "text" || cur.t === "code" || cur.t === "mark") s += cur.v;
      else if (cur.t === "br") s += " ";
      else if (cur.t === "delim") s += cur.ch.repeat(cur.len);
      else if (cur.c) s += flattenText(cur.c);
    }
    return s;
  }

  // Parse the destination (URL) of a link or image, starting after "("
  function parseLinkDest(src, start) {
    var i = start;
    var n = src.length;
    while (i < n && (src[i] === " " || src[i] === "\t")) i++;
    if (i >= n) return { err: "eof" };
    var href = "";
    if (src[i] === "<") {
      i++;
      var s0 = i;
      while (i < n && src[i] !== ">" && src[i] !== "\n" && src[i] !== "<") {
        if (src[i] === "\\" && i + 1 < n) i += 2;
        else i++;
      }
      if (i >= n) return { err: "eof" };
      if (src[i] !== ">") return null;
      href = unescapeAscii(src.slice(s0, i));
      i++;
    } else {
      var s1 = i;
      var parens = 0;
      while (i < n) {
        var ch = src[i];
        if (ch === "\\") {
          if (i + 1 < n) i += 2;
          else return { err: "eof" };
        } else if (ch === "(") {
          parens++;
          if (parens > 32) return null;
          i++;
        } else if (ch === ")") {
          if (parens === 0) break;
          parens--;
          i++;
        } else if (ch === " " || ch === "\t" || ch === "\n") {
          break;
        } else {
          i++;
        }
      }
      if (i >= n) return { err: "eof" };
      href = unescapeAscii(src.slice(s1, i));
    }
    while (i < n && (src[i] === " " || src[i] === "\t")) i++;
    if (i < n && (src[i] === '"' || src[i] === "'")) {
      var q = src[i++];
      while (i < n && src[i] !== q && src[i] !== "\n") {
        if (src[i] === "\\" && i + 1 < n) i += 2;
        else i++;
      }
      if (i >= n) return { err: "eof" };
      if (src[i] !== q) return null;
      i++;
      while (i < n && (src[i] === " " || src[i] === "\t")) i++;
    }
    if (i >= n) return { err: "eof" };
    if (src[i] !== ")") return null;
    return { href: href, endPos: i + 1 };
  }

  // Turn a doubly linked list of inline nodes into an array with emphasis resolved (O(N))
  function resolveInlineList(head, tail) {
    var stack = [];
    var bottoms = Object.create(null);

    function clampBottoms(lim) {
      for (var k in bottoms) {
        if (bottoms[k] > lim) bottoms[k] = lim;
      }
    }

    var cur = head;
    while (cur) {
      var next = cur.next;
      if (cur.t === "delim") {
        while (cur.len > 0 && cur.canClose) {
          var key = cur.ch + "_" + (cur.origLen % 3) + "_" + (cur.canOpen ? 1 : 0);
          var bot = bottoms[key] || 0;
          var found = -1;
          for (var j = stack.length - 1; j >= bot; j--) {
            var op = stack[j];
            if (op.ch !== cur.ch || !op.canOpen) continue;
            if (
              (op.canClose || cur.canOpen) &&
              (op.origLen + cur.origLen) % 3 === 0 &&
              (op.origLen % 3 !== 0 || cur.origLen % 3 !== 0)
            ) {
              continue;
            }
            found = j;
            break;
          }
          if (found === -1) {
            bottoms[key] = stack.length;
            break;
          }

          var opener = stack[found];
          var useLen = cur.ch === "~" ? 2 : opener.len >= 2 && cur.len >= 2 ? 2 : 1;

          // Turn the intermediate delimiters left unclosed into literal text
          for (var m = found + 1; m < stack.length; m++) {
            var dm = stack[m];
            dm.t = "text";
            dm.v = dm.ch.repeat(dm.len);
          }
          stack.length = opener.len > useLen ? found + 1 : found;
          clampBottoms(stack.length);

          // Collect the nodes between opener and cur
          var children = [];
          var p = opener.next;
          while (p && p !== cur) {
            var pn = p.next;
            if (p.t === "delim") {
              p = { t: "text", v: p.ch.repeat(p.len) };
            } else if (p.t === "mark") {
              p = { t: "text", v: p.v };
            } else {
              delete p.prev;
              delete p.next;
            }
            if (
              p.t === "text" &&
              children.length > 0 &&
              children[children.length - 1].t === "text"
            ) {
              children[children.length - 1].v += p.v;
            } else {
              children.push(p);
            }
            p = pn;
          }

          var tag = useLen === 2 ? (cur.ch === "~" ? "s" : "b") : "i";
          var wrap = { t: tag, c: children, prev: null, next: null };

          opener.len -= useLen;
          cur.len -= useLen;

          var left = opener.len > 0 ? opener : opener.prev;
          var right = cur.len > 0 ? cur : cur.next;

          if (left) left.next = wrap;
          else head = wrap;
          wrap.prev = left;

          if (right) right.prev = wrap;
          else tail = wrap;
          wrap.next = right;
        }

        if (cur.len > 0 && cur.canOpen) {
          stack.push(cur);
        }
      }
      cur = next;
    }

    // Build the final array, joining adjacent text nodes
    var out = [];
    for (var nodo = head, sig; nodo; nodo = sig) {
      sig = nodo.next;          // saved first: below, `it` may be replaced by a new text node
      var it = nodo;
      if (it.t === "delim") {
        it = { t: "text", v: it.ch.repeat(it.len) };
      } else if (it.t === "mark") {
        it = { t: "text", v: it.v };
      } else {
        delete it.prev;
        delete it.next;
      }
      if (it.t === "text") {
        if (out.length > 0 && out[out.length - 1].t === "text") {
          out[out.length - 1].v += it.v;
        } else if (it.v.length > 0) {
          out.push(it);
        }
      } else {
        out.push(it);
      }
    }
    return out;
  }

  function parseInline(src) {
    if (!src) return [];
    var n = src.length;
    var head = null;
    var tail = null;
    var brackets = [];
    var failedBacktick = Object.create(null);
    var noCloseParen = false;

    function pushNode(node) {
      node.prev = tail;
      node.next = null;
      if (tail) tail.next = node;
      else head = node;
      tail = node;
      return node;
    }

    function pushText(v) {
      if (!v) return;
      if (tail && tail.t === "text") {
        tail.v += v;
      } else {
        pushNode({ t: "text", v: v });
      }
    }

    function skipLineSpaces(pos) {
      while (pos < n && (src[pos] === " " || src[pos] === "\t")) pos++;
      return pos;
    }

    var i = 0;
    while (i < n) {
      var ch = src[i];

      // Escapes and hard breaks with "\"
      if (ch === "\\" && i + 1 < n) {
        var nx = src[i + 1];
        if (nx === "\n") {
          pushNode({ t: "br" });
          i = skipLineSpaces(i + 2);
          continue;
        }
        if (RE_PUNCT.test(nx)) {
          pushText(nx);
          i += 2;
          continue;
        }
        pushText("\\");
        i++;
        continue;
      }

      // Spaces and line breaks (2+ spaces before \n => br)
      if (ch === " ") {
        var sp = 1;
        while (i + sp < n && src[i + sp] === " ") sp++;
        if (i + sp < n && src[i + sp] === "\n") {
          if (sp >= 2) pushNode({ t: "br" });
          else pushText(" ");
          i = skipLineSpaces(i + sp + 1);
        } else {
          pushText(src.slice(i, i + sp));
          i += sp;
        }
        continue;
      }

      if (ch === "\n") {
        pushText(" ");
        i = skipLineSpaces(i + 1);
        continue;
      }

      // Inline code `...` or ``...``
      if (ch === "`") {
        var k = 1;
        while (i + k < n && src[i + k] === "`") k++;
        var closedAt = -1;
        if (!failedBacktick[k]) {
          var j = i + k;
          while (j < n) {
            if (src[j] === "`") {
              var k2 = 1;
              while (j + k2 < n && src[j + k2] === "`") k2++;
              if (k2 === k) {
                closedAt = j;
                break;
              }
              j += k2;
            } else {
              j++;
            }
          }
          if (closedAt === -1) failedBacktick[k] = true;
        }
        if (closedAt !== -1) {
          var code = src.slice(i + k, closedAt).replace(/\n/g, " ");
          if (
            code.length >= 2 &&
            code[0] === " " &&
            code[code.length - 1] === " " &&
            /[^ ]/.test(code)
          ) {
            code = code.slice(1, -1);
          }
          pushNode({ t: "code", v: code });
          i = closedAt + k;
          continue;
        }
        pushText("`".repeat(k));
        i += k;
        continue;
      }

      // Image ![alt](url)
      if (ch === "!" && i + 1 < n && src[i + 1] === "[") {
        var imgMark = pushNode({ t: "mark", v: "![" });
        brackets.push({ isImg: true, node: imgMark });
        i += 2;
        continue;
      }

      // Opening bracket [
      if (ch === "[") {
        var brMark = pushNode({ t: "mark", v: "[" });
        brackets.push({ isImg: false, node: brMark });
        i++;
        continue;
      }

      // Closing bracket ]
      if (ch === "]" && brackets.length > 0) {
        var br = brackets.pop();
        if (i + 1 < n && src[i + 1] === "(" && !noCloseParen) {
          var dest = parseLinkDest(src, i + 2);
          if (dest && dest.err === "eof") {
            noCloseParen = true;
            dest = null;
          }
          if (dest) {
            // Detach the inner sublist (br.node.next .. tail)
            var subHead = br.node.next;
            var subTail = subHead ? tail : null;
            if (subHead) subHead.prev = null;
            if (subTail) subTail.next = null;

            // Cut br.node .. tail from the main list
            var before = br.node.prev;
            if (before) before.next = null;
            else head = null;
            tail = before;

            if (br.isImg) {
              pushText(flattenListText(subHead));
            } else {
              var href = safeHref(dest.href);
              if (href) {
                // Avoid nested <a> when the link text contains a bare URL
                for (var u = subHead; u; u = u.next) {
                  if (u.t === "a") {
                    u.t = "text";
                    u.v = flattenText(u.c);
                    delete u.href;
                    delete u.c;
                  }
                }
                pushNode({ t: "a", href: href, c: resolveInlineList(subHead, subTail) });
              } else {
                pushText(flattenListText(subHead));
              }
            }
            i = dest.endPos;
            continue;
          }
        }
        pushText("]");
        i++;
        continue;
      }

      // Bare http:// or https:// URLs
      if (
        (ch === "h" || ch === "H") &&
        (i === 0 || !/[a-zA-Z0-9]/.test(src[i - 1])) &&
        /^https?:\/\//i.test(src.slice(i, i + 8))
      ) {
        var uEnd = i + (src[i + 4] === "s" || src[i + 4] === "S" ? 8 : 7);
        while (uEnd < n) {
          var uc = src[uEnd];
          if (
            RE_WS.test(uc) ||
            uc === "<" ||
            uc === ">" ||
            uc === '"' ||
            uc === "'" ||
            uc === "`" ||
            uc === "[" ||
            uc === "]"
          ) {
            break;
          }
          uEnd++;
        }
        var rawUrl = src.slice(i, uEnd);
        while (rawUrl.length > 0) {
          var last = rawUrl[rawUrl.length - 1];
          if (".,;:!?*_~".indexOf(last) !== -1) {
            rawUrl = rawUrl.slice(0, -1);
          } else if (last === ")") {
            var opens = 0;
            var closes = 0;
            for (var pIdx = 0; pIdx < rawUrl.length; pIdx++) {
              if (rawUrl[pIdx] === "(") opens++;
              else if (rawUrl[pIdx] === ")") closes++;
            }
            if (closes > opens) rawUrl = rawUrl.slice(0, -1);
            else break;
          } else {
            break;
          }
        }
        var minLen = rawUrl.toLowerCase().indexOf("https://") === 0 ? 8 : 7;
        if (rawUrl.length > minLen) {
          pushNode({
            t: "a",
            href: rawUrl,
            c: [{ t: "text", v: rawUrl }]
          });
          i += rawUrl.length;
          continue;
        }
      }

      // Delimitadores *, _, ~~
      if (ch === "*" || ch === "_" || ch === "~") {
        var dLen = 1;
        while (i + dLen < n && src[i + dLen] === ch) dLen++;
        if (ch === "~" && dLen !== 2) {
          pushText("~".repeat(dLen));
          i += dLen;
          continue;
        }
        var prevCh = i > 0 ? src[i - 1] : "";
        var nextCh = i + dLen < n ? src[i + dLen] : "";
        var leftFlank =
          !isWs(nextCh) && (!isPunct(nextCh) || isWs(prevCh) || isPunct(prevCh));
        var rightFlank =
          !isWs(prevCh) && (!isPunct(prevCh) || isWs(nextCh) || isPunct(nextCh));
        var canOpen = leftFlank;
        var canClose = rightFlank;
        if (ch === "_") {
          canOpen = leftFlank && !isWord(prevCh);
          canClose = rightFlank && !isWord(nextCh);
        }
        if (canOpen || canClose) {
          pushNode({
            t: "delim",
            ch: ch,
            len: dLen,
            origLen: dLen,
            canOpen: canOpen,
            canClose: canClose
          });
        } else {
          pushText(ch.repeat(dLen));
        }
        i += dLen;
        continue;
      }

      // Skip plain text quickly up to the next special character
      var start = i;
      i++;
      while (i < n) {
        var c = src[i];
        if (
          c === "\\" ||
          c === " " ||
          c === "\n" ||
          c === "`" ||
          c === "!" ||
          c === "[" ||
          c === "]" ||
          c === "*" ||
          c === "_" ||
          c === "~" ||
          c === "h" ||
          c === "H"
        ) {
          break;
        }
        i++;
      }
      pushText(src.slice(start, i));
    }

    return resolveInlineList(head, tail);
  }

  // --- Block helpers ---

  function countIndent(ws) {
    var col = 0;
    for (var i = 0; i < ws.length; i++) {
      col += ws[i] === "\t" ? 4 - (col % 4) : 1;
    }
    return col;
  }

  function stripIndent(line, cols) {
    var col = 0;
    var i = 0;
    while (i < line.length && col < cols) {
      if (line[i] === " ") {
        col++;
        i++;
      } else if (line[i] === "\t") {
        var step = 4 - (col % 4);
        if (col + step > cols) {
          return " ".repeat(col + step - cols) + line.slice(i + 1);
        }
        col += step;
        i++;
      } else {
        break;
      }
    }
    return line.slice(i);
  }

  function lineIndent(line) {
    var m = line.match(/^([ \t]*)/);
    return countIndent(m ? m[1] : "");
  }

  function parseListMarker(line) {
    var m = line.match(RE_UL);
    if (m) {
      return {
        type: "ul",
        mark: m[2],
        indent: countIndent(m[1]),
        start: 1,
        content: m[3] || ""
      };
    }
    m = line.match(RE_OL);
    if (m) {
      return {
        type: "ol",
        mark: m[3],
        indent: countIndent(m[1]),
        start: parseInt(m[2], 10),
        content: m[4] || ""
      };
    }
    return null;
  }

  function isFenceOpen(line) {
    var m = line.match(RE_FENCE);
    if (!m) return false;
    if (m[1][0] === "`" && m[2].indexOf("`") !== -1) return false;
    return true;
  }

  // Split a GFM row, respecting escaped \| and `...`
  function splitTableRow(line) {
    var s = line.trim();
    if (s[0] === "|") s = s.slice(1);
    if (s.length > 0 && s[s.length - 1] === "|") {
      var bs = 0;
      for (var p = s.length - 2; p >= 0 && s[p] === "\\"; p--) bs++;
      if (bs % 2 === 0) s = s.slice(0, -1);
    }
    var cells = [];
    var cur = "";
    var i = 0;
    while (i < s.length) {
      var ch = s[i];
      if (ch === "\\" && i + 1 < s.length) {
        cur += s.slice(i, i + 2);
        i += 2;
      } else if (ch === "`") {
        var k = 1;
        while (i + k < s.length && s[i + k] === "`") k++;
        var j = i + k;
        var close = -1;
        while (j < s.length) {
          if (s[j] === "`") {
            var k2 = 1;
            while (j + k2 < s.length && s[j + k2] === "`") k2++;
            if (k2 === k) {
              close = j + k2;
              break;
            }
            j += k2;
          } else {
            j++;
          }
        }
        if (close !== -1) {
          cur += s.slice(i, close);
          i = close;
        } else {
          cur += s.slice(i, i + k);
          i += k;
        }
      } else if (ch === "|") {
        cells.push(cur.trim());
        cur = "";
        i++;
      } else {
        cur += ch;
        i++;
      }
    }
    cells.push(cur.trim());
    return cells;
  }

  function tryParseTableHeader(lines, idx) {
    if (idx + 1 >= lines.length) return null;
    var hLine = lines[idx];
    var sLine = lines[idx + 1];
    if (hLine.indexOf("|") === -1 && sLine.indexOf("|") === -1) return null;
    var sep = splitTableRow(sLine);
    if (sep.length === 0) return null;
    var align = [];
    for (var c = 0; c < sep.length; c++) {
      if (!RE_SEP.test(sep[c])) return null;
      var l = sep[c][0] === ":";
      var r = sep[c][sep[c].length - 1] === ":";
      align.push(l && r ? "center" : l ? "left" : r ? "right" : "");
    }
    var headCells = splitTableRow(hLine);
    if (headCells.length !== sep.length) return null;
    return { headCells: headCells, align: align };
  }

  // An edit from a local agent (`<<<<<<< SEARCH / ======= / >>>>>>> REPLACE`), shown as a diff.
  function parseEdit(lines, start) {
    var mid = -1, end = start + 1;
    while (end < lines.length && !RE_EDIT_END.test(lines[end])) {
      if (mid < 0 && RE_EDIT_MID.test(lines[end])) mid = end;
      end++;
    }
    var before = lines.slice(start + 1, mid < 0 ? end : mid);
    var after = mid < 0 ? [] : lines.slice(mid + 1, end);
    var head = 0, tail = 0, shared = Math.min(before.length, after.length);
    while (head < shared && before[head] === after[head]) head++;
    while (tail < shared - head && before[before.length - 1 - tail] === after[after.length - 1 - tail]) tail++;
    var mark = function (sign) { return function (l) { return sign + l; }; };
    var out = before.slice(0, head).map(mark("  "))
      .concat(before.slice(head, before.length - tail).map(mark("- ")))
      .concat(after.slice(head, after.length - tail).map(mark("+ ")))
      .concat(before.slice(before.length - tail).map(mark("  ")));
    return { text: out.join("\n"), next: end + 1 };
  }

  function editPath(line) {
    var path = line.trim().replace(/^[`*]+|[`*:]+$/g, "");
    return /^[^\s<>|"?*]+\.[A-Za-z0-9]+$|^[^\s<>|"?*]*\/[^\s<>|"?*]+$/.test(path) ? path : "";
  }

  function isBlockInterrupt(line, depth) {
    if (RE_EDIT.test(line)) return true;
    if (isFenceOpen(line)) return true;
    if (RE_HDR.test(line)) return true;
    if (RE_HR.test(line)) return true;
    if (depth < MAX_PROF) {
      if (RE_QUOTE.test(line)) return true;
      if (parseListMarker(line)) return true;
    }
    return false;
  }

  function parseBlocks(lines, depth) {
    var blocks = [];
    var i = 0;
    var n = lines.length;

    while (i < n) {
      var line = lines[i];

      // Blank line
      if (/^[ \t]*$/.test(line)) {
        i++;
        continue;
      }

      if (RE_EDIT.test(line)) {
        var edit = parseEdit(lines, i);
        var shown = { t: "code", lang: "diff", text: edit.text };
        var named = i > 0 ? editPath(lines[i - 1]) : "";
        if (named) {
          shown.file = named;
          // The path alone on its line becomes the header of the diff.
          if (blocks.length && blocks[blocks.length - 1].t === "p" && (i === 1 || !lines[i - 2].trim())) blocks.pop();
        }
        blocks.push(shown);
        i = edit.next;
        continue;
      }

      // Code block with ``` or ~~~
      var fm = line.match(RE_FENCE);
      if (fm && !(fm[1][0] === "`" && fm[2].indexOf("`") !== -1)) {
        var fCh = fm[1][0];
        var fLen = fm[1].length;
        var rawLang = fm[2].trim();
        var lang = RE_LANG.test(rawLang) ? rawLang : "";
        var j = i + 1;
        var codeLines = null;
        while (j < n) {
          var cm = lines[j].match(RE_FENCE_FIN);
          if (cm && cm[1][0] === fCh && cm[1].length >= fLen) {
            codeLines = lines.slice(i + 1, j);
            i = j + 1;
            break;
          }
          j++;
        }
        if (!codeLines) {
          codeLines = lines.slice(i + 1);
          i = n;
        }
        blocks.push({ t: "code", lang: lang, text: codeLines.join("\n") });
        continue;
      }

      // Heading
      var hm = line.match(RE_HDR);
      if (hm) {
        var hTxt = hm[2]
          .replace(/[ \t]+$/, "")
          .replace(/[ \t]+#+$/, "")
          .replace(/[ \t]+$/, "");
        blocks.push({ t: "h", level: hm[1].length, inl: parseInline(hTxt) });
        i++;
        continue;
      }

      // Horizontal rule
      if (RE_HR.test(line)) {
        blocks.push({ t: "hr" });
        i++;
        continue;
      }

      // Quote (up to level MAX_PROF)
      if (depth < MAX_PROF && RE_QUOTE.test(line)) {
        var qLines = [];
        while (i < n) {
          var qm = lines[i].match(RE_QUOTE);
          if (!qm) break;
          qLines.push(qm[1]);
          i++;
        }
        blocks.push({ t: "quote", blocks: parseBlocks(qLines, depth + 1) });
        continue;
      }

      // ul / ol list (up to level MAX_PROF)
      var lm = depth < MAX_PROF ? parseListMarker(line) : null;
      if (lm) {
        var listType = lm.type;
        var baseIndent = lm.indent;
        var startNum = lm.start;
        var items = [];

        while (i < n) {
          var cur = parseListMarker(lines[i]);
          if (
            !cur ||
            cur.type !== listType ||
            cur.mark !== lm.mark ||       // changing the marker (- to *, . to ")") starts a new list
            cur.indent < baseIndent ||
            cur.indent >= baseIndent + 2
          ) {
            break;
          }

          var first = cur.content;
          var hasCheck = false;
          var checkVal = false;
          var ckm = first.match(RE_CHECK);
          if (ckm) {
            hasCheck = true;
            checkVal = ckm[1] !== " ";
            first = ckm[2] || "";
          }

          var itemLines = [first];
          i++;

          while (i < n) {
            if (/^[ \t]*$/.test(lines[i])) {
              var k = i + 1;
              while (k < n && /^[ \t]*$/.test(lines[k])) k++;
              if (k >= n) {
                i = n;
                break;
              }
              if (lineIndent(lines[k]) >= baseIndent + 2) {
                while (i < k) {
                  itemLines.push("");
                  i++;
                }
                continue;
              }
              i = k;
              break;
            }

            if (lineIndent(lines[i]) >= baseIndent + 2) {
              itemLines.push(stripIndent(lines[i], baseIndent + 2));
              i++;
              continue;
            }

            break;
          }

          while (itemLines.length > 0 && /^[ \t]*$/.test(itemLines[itemLines.length - 1])) {
            itemLines.pop();
          }

          var itemBlocks = parseBlocks(itemLines, depth + 1);
          if (hasCheck) {
            items.push({ check: checkVal, blocks: itemBlocks });
          } else {
            items.push(itemBlocks);
          }
        }

        if (listType === "ol") {
          blocks.push({ t: "ol", start: startNum, items: items });
        } else {
          blocks.push({ t: "ul", items: items });
        }
        continue;
      }

      // GFM table
      var tbl = tryParseTableHeader(lines, i);
      if (tbl) {
        var head = [];
        for (var hc = 0; hc < tbl.headCells.length; hc++) {
          head.push(parseInline(tbl.headCells[hc]));
        }
        var rows = [];
        i += 2;
        while (i < n && !/^[ \t]*$/.test(lines[i]) && lines[i].indexOf("|") !== -1) {
          if (isBlockInterrupt(lines[i], depth)) break;
          var rCells = splitTableRow(lines[i]);
          var row = [];
          for (var rc = 0; rc < head.length; rc++) {
            row.push(parseInline(rc < rCells.length ? rCells[rc] : ""));
          }
          rows.push(row);
          i++;
        }
        blocks.push({ t: "table", head: head, align: tbl.align, rows: rows });
        continue;
      }

      // Beyond MAX_PROF, lists and quotes stay as plain text
      if (depth >= MAX_PROF && (RE_QUOTE.test(line) || parseListMarker(line))) {
        blocks.push({ t: "p", inl: [{ t: "text", v: line.trim() }] });
        i++;
        continue;
      }

      // Paragraph
      var para = [];
      while (i < n && !/^[ \t]*$/.test(lines[i])) {
        if (para.length > 0) {
          if (isBlockInterrupt(lines[i], depth)) break;
          if (tryParseTableHeader(lines, i)) break;
          if (depth >= MAX_PROF && (RE_QUOTE.test(lines[i]) || parseListMarker(lines[i]))) {
            break;
          }
        }
        para.push(lines[i].replace(/^[ \t]+/, ""));
        i++;
      }
      blocks.push({ t: "p", inl: parseInline(para.join("\n")) });
    }

    return blocks;
  }

  function parse(text) {
    if (typeof text !== "string" || text.length === 0) return [];
    var lines = text.replace(/\r\n?/g, "\n").split("\n");
    return parseBlocks(lines, 0);
  }

  // --- Safe DOM renderer (no innerHTML) ---

  function renderInline(nodes, parent) {
    for (var i = 0; i < nodes.length; i++) {
      var n = nodes[i];
      if (n.t === "text") {
        parent.appendChild(document.createTextNode(n.v));
      } else if (n.t === "code") {
        var c = document.createElement("code");
        c.textContent = n.v;
        parent.appendChild(c);
      } else if (n.t === "br") {
        parent.appendChild(document.createElement("br"));
      } else if (n.t === "b" || n.t === "i" || n.t === "s") {
        var tag = n.t === "b" ? "strong" : n.t === "i" ? "em" : "del";
        var el = document.createElement(tag);
        renderInline(n.c, el);
        parent.appendChild(el);
      } else if (n.t === "a") {
        var a = document.createElement("a");
        var href = safeHref(n.href);
        if (href) a.setAttribute("href", href);
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        renderInline(n.c, a);
        parent.appendChild(a);
      }
    }
  }

  function renderCodeBlock(b, parent, opts) {
    var wrap = document.createElement("div");
    wrap.className = "codeblock";

    var hdr = document.createElement("div");
    hdr.className = "cb-h";

    var lbl = document.createElement("span");
    lbl.textContent = b.file || b.lang || "";
    if (b.file) wrap.setAttribute("data-file", b.file);

    var btn = document.createElement("button");
    btn.type = "button";
    btn.className = "copy";
    btn.textContent = mdText("copy_code");

    var timer = null;
    btn.addEventListener("click", function () {
      if (timer) clearTimeout(timer);
      var ok = function () {
        btn.textContent = mdText("copied_code");
        timer = setTimeout(function () {
          btn.textContent = mdText("copy_code");
          timer = null;
        }, 1500);
        if (opts && typeof opts.onCopy === "function") opts.onCopy(b.text);
      };
      var fail = function () {
        btn.textContent = mdText("copy_failed");
        timer = setTimeout(function () {
          btn.textContent = mdText("copy_code");
          timer = null;
        }, 1500);
      };
      // Fallback without the clipboard API (window lacks permission): hidden selection + execCommand.
      var viejo = function () {
        var ta = document.createElement("textarea");
        ta.value = b.text;
        ta.setAttribute("readonly", "");
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        var hecho = false;
        try { hecho = document.execCommand("copy"); } catch (e) { hecho = false; }
        ta.remove();
        if (hecho) ok(); else fail();
      };
      if (
        typeof navigator !== "undefined" &&
        navigator.clipboard &&
        typeof navigator.clipboard.writeText === "function"
      ) {
        navigator.clipboard.writeText(b.text).then(ok, viejo);
      } else {
        viejo();
      }
    });

    hdr.appendChild(lbl);
    hdr.appendChild(btn);

    var pre = document.createElement("pre");
    var code = document.createElement("code");
    if (b.lang) code.className = "lang-" + b.lang;
    code.textContent = b.text;
    pre.appendChild(code);

    wrap.appendChild(hdr);
    wrap.appendChild(pre);
    parent.appendChild(wrap);
  }

  function renderBlocks(blocks, parent, opts) {
    for (var i = 0; i < blocks.length; i++) {
      var b = blocks[i];
      if (b.t === "h") {
        var h = document.createElement("h" + b.level);
        renderInline(b.inl, h);
        parent.appendChild(h);
      } else if (b.t === "p") {
        var p = document.createElement("p");
        renderInline(b.inl, p);
        parent.appendChild(p);
      } else if (b.t === "code") {
        renderCodeBlock(b, parent, opts);
      } else if (b.t === "ul" || b.t === "ol") {
        var list = document.createElement(b.t);
        if (b.t === "ol" && b.start !== 1) list.start = b.start;
        for (var j = 0; j < b.items.length; j++) {
          var item = b.items[j];
          var li = document.createElement("li");
          var itemBlocks = Array.isArray(item) ? item : item.blocks;
          if (!Array.isArray(item) && typeof item.check === "boolean") {
            var cb = document.createElement("input");
            cb.type = "checkbox";
            cb.disabled = true;
            cb.checked = item.check;
            li.appendChild(cb);
          }
          renderBlocks(itemBlocks, li, opts);
          list.appendChild(li);
        }
        parent.appendChild(list);
      } else if (b.t === "quote") {
        var bq = document.createElement("blockquote");
        renderBlocks(b.blocks, bq, opts);
        parent.appendChild(bq);
      } else if (b.t === "hr") {
        parent.appendChild(document.createElement("hr"));
      } else if (b.t === "table") {
        var tbl = document.createElement("table");
        var thead = document.createElement("thead");
        var htr = document.createElement("tr");
        for (var hc = 0; hc < b.head.length; hc++) {
          var th = document.createElement("th");
          if (b.align[hc]) th.style.textAlign = b.align[hc];
          renderInline(b.head[hc], th);
          htr.appendChild(th);
        }
        thead.appendChild(htr);
        tbl.appendChild(thead);

        var tbody = document.createElement("tbody");
        for (var r = 0; r < b.rows.length; r++) {
          var rtr = document.createElement("tr");
          for (var rc = 0; rc < b.rows[r].length; rc++) {
            var td = document.createElement("td");
            if (b.align[rc]) td.style.textAlign = b.align[rc];
            renderInline(b.rows[r][rc], td);
            rtr.appendChild(td);
          }
          tbody.appendChild(rtr);
        }
        tbl.appendChild(tbody);
        parent.appendChild(tbl);
      }
    }
  }

  function render(text, opts) {
    var rootEl = document.createElement("div");
    rootEl.className = "md";
    renderBlocks(parse(text), rootEl, opts || {});
    return rootEl;
  }

  root.Md = { parse: parse, render: render };
})(typeof globalThis !== "undefined" ? globalThis : this);
