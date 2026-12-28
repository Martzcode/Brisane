//! Search in a page. Servo has none: the page gives its text, and is then told what to select. What
//! is searched is not given to it, but it can see what gets selected.

use std::cell::RefCell;
use std::rc::Rc;

use servo::{JSValue, WebView};

use super::find::{FindResult, FindStep, choose, find_all};

/// Gives the position of what is on screen, then the visible text. Keeps where each piece of it
/// comes from for `SELECT`.
const READ: &str = r#"(() => {
    const pieces = [];
    let text = "";
    const separate = () => { if (text && !text.endsWith("\0")) text += "\0"; };
    const visit = (parent, isVisible) => {
        for (const node of parent.childNodes) {
            if (text.length > 2e7) return;
            if (node.nodeType === Node.TEXT_NODE) {
                if (!isVisible || !node.length) continue;
                pieces.push({ node, start: text.length });
                text += node.data.replaceAll("\0", " ");
            } else if (node.nodeType === Node.ELEMENT_NODE) {
                const style = getComputedStyle(node);
                if (style.display === "none") continue;
                if (node.localName === "br") { text += "\n"; continue; }
                if (["textarea", "select", "svg", "canvas"].includes(node.localName)) continue;
                const isInline = /^(inline|contents)/.test(style.display);
                if (!isInline) separate();
                visit(node.shadowRoot || node, style.visibility === "visible");
                if (!isInline) separate();
            }
        }
    };
    visit(document, true);
    // Servo knows the position of the elements only.
    let [low, high] = [0, pieces.length];
    while (low < high) {
        const middle = (low + high) >> 1;
        const { node } = pieces[middle];
        const parent = node.parentElement || node.getRootNode().host;
        if (parent.getBoundingClientRect().bottom < 0) low = middle + 1;
        else high = middle;
    }
    const start = low < pieces.length ? pieces[low].start : 0;
    Object.defineProperty(window, "__brisaneText", { value: pieces, configurable: true });
    return start + "\n" + text;
})()"#;
const SELECT: &str = r#"((start, end) => {
    const pieces = window.__brisaneText;
    const locate = (position, isEnd) => {
        let [low, high] = [0, pieces.length];
        while (low < high) {
            const middle = (low + high) >> 1;
            const from = pieces[middle].start;
            if (isEnd ? from < position : from <= position) low = middle + 1;
            else high = middle;
        }
        const { node, start } = pieces[Math.max(low - 1, 0)];
        return [node, Math.min(position - start, node.length)];
    };
    const [first, from] = locate(start, false);
    const [last, to] = locate(end, true);
    if (!first.isConnected || !last.isConnected) return;
    const range = document.createRange();
    range.setStart(first, from);
    range.setEnd(last, to);
    const parentOf = node => node.parentElement || node.getRootNode().host;
    // Servo knows the position of the elements only. For the text, it is found from the lines there
    // should be before it.
    const locateLine = () => {
        const isInline = node => /^(inline|contents)$/.test(getComputedStyle(node).display);
        const parent = parentOf(first);
        if (!parent) return null;
        if (isInline(parent)) {
            const lines = [...parent.getClientRects()].filter(line => line.width > 0);
            const width = lines.reduce((sum, line) => sum + line.width, 0);
            let left = width * from / first.length;
            const line = lines.find(line => (left -= line.width) < 0) || lines.at(-1);
            if (line) return { x: line.right + Math.min(left, 0), y: (line.top + line.bottom) / 2 };
        }
        let child = first;
        while (parentOf(child) && isInline(parentOf(child))) child = parentOf(child);
        const block = parentOf(child);
        if (!block) return null;
        const style = getComputedStyle(block);
        const box = block.getBoundingClientRect();
        let { top, bottom } = box;
        // The other blocks next to the text are not part of its lines.
        const isBlock = node => {
            if (node.nodeType !== Node.ELEMENT_NODE) return false;
            const { display, float, position } = getComputedStyle(node);
            return !/^(inline|contents|none)/.test(display) && float === "none"
                && !/absolute|fixed/.test(position);
        };
        const siblings = [child];
        for (let node = child.previousSibling; node; node = node.previousSibling) {
            if (isBlock(node)) { top = node.getBoundingClientRect().bottom; break; }
            siblings.unshift(node);
        }
        for (let node = child.nextSibling; node; node = node.nextSibling) {
            if (isBlock(node)) { bottom = node.getBoundingClientRect().top; break; }
            siblings.push(node);
        }
        const isKept = style.whiteSpace.startsWith("pre");
        const tidy = text => isKept ? text : text.replace(/\s+/g, " ");
        let [text, offset] = ["", 0];
        const add = node => {
            if (node === first) offset = text.length + tidy(node.data.slice(0, from)).length;
            if (node.nodeType === Node.TEXT_NODE) text += tidy(node.data);
            else if (node.localName === "br") text += "\n";
            else if (!/^(script|style)$/.test(node.localName)) node.childNodes.forEach(add);
        };
        siblings.forEach(add);
        const letter = parseFloat(style.fontSize) * (/mono/.test(style.fontFamily) ? 0.6 : 0.47);
        const isWrapped = !/^(pre|nowrap)$/.test(style.whiteSpace);
        const length = isWrapped ? Math.max(box.width / letter, 1) : Infinity;
        let [line, count, start] = [0, 0, 0];
        for (const part of text.split("\n")) {
            if (offset >= start) line = count + Math.floor((offset - start) / length);
            count += Math.max(Math.ceil(part.length / length), 1);
            start += part.length + 1;
        }
        const column = offset - text.lastIndexOf("\n", offset - 1) - 1;
        const x = isWrapped ? box.left + box.width / 2 : box.left + column * letter - block.scrollLeft;
        if (block.scrollHeight > block.clientHeight && block.clientHeight) {
            top -= block.scrollTop;
            if (bottom === box.bottom) bottom = top + block.scrollHeight;
        }
        return { x, y: top + (bottom - top) * (line + 0.5) / count };
    };
    const scroll = { block: "center", inline: "nearest", behavior: "instant" };
    parentOf(first)?.scrollIntoView(scroll);
    // The text may be larger than the areas it is in, from the closest one to the window.
    for (let area = parentOf(first); area; area = parentOf(area)) {
        const isRoot = area === document.documentElement;
        const { overflowX, overflowY } = getComputedStyle(area);
        const canScroll = overflow => /auto|scroll|hidden/.test(overflow);
        if (!isRoot && !canScroll(overflowX) && !canScroll(overflowY)) continue;
        const place = locateLine();
        if (!place) break;
        const box = isRoot
            ? { left: 0, top: 0, right: innerWidth, bottom: innerHeight }
            : area.getBoundingClientRect();
        const left = place.x < box.left || place.x > box.right - 20
            ? place.x - (box.left + box.right) / 2 : 0;
        const top = place.y < box.top + 10 || place.y > box.bottom - 10
            ? place.y - (box.top + box.bottom) / 2 : 0;
        if (left || top) (isRoot ? window : area).scrollBy({ left, top, behavior: "instant" });
    }
    // The selection is grey until the page has been clicked otherwise.
    if (!document.hasFocus()) focus();
    getSelection().setBaseAndExtent(first, from, last, to);
})"#;

/// Search going on in a page.
pub(super) struct Finder {
    pub webview: WebView,
    searched: String,
    /// Where the last match was, if one was shown.
    position: Option<usize>,
    /// Steps still to do, once the page has answered.
    steps: Vec<FindStep>,
    is_reading: bool,
    /// Whether what was found is still shown in the page.
    is_selected: bool,
    text: Rc<RefCell<Option<Option<String>>>>,
    result: Option<FindResult>,
}

impl Finder {
    pub fn new(webview: WebView) -> Self {
        Self {
            webview,
            searched: String::new(),
            position: None,
            steps: Vec::new(),
            is_reading: false,
            is_selected: false,
            text: Rc::default(),
            result: None,
        }
    }

    pub fn result(&self) -> Option<FindResult> {
        self.result
    }

    pub fn find(&mut self, searched: &str, step: FindStep) {
        if self.searched != searched {
            searched.clone_into(&mut self.searched);
            self.steps.clear();
            self.result = None;
        }
        self.steps.push(step);
        self.poll();
    }

    /// To be called regularly.
    pub fn poll(&mut self) {
        if let Some(text) = self.text.take() {
            self.is_reading = false;
            self.show(&text.unwrap_or_default());
        }
        if self.is_reading || self.steps.is_empty() {
            return;
        }
        // The page may have changed since the last time.
        self.is_reading = true;
        let slot = self.text.clone();
        self.webview.evaluate_javascript(READ, move |result| {
            slot.replace(Some(match result {
                Ok(JSValue::String(text)) => Some(text),
                _ => None,
            }));
        });
    }

    fn show(&mut self, reply: &str) {
        let (on_screen, text) = reply.split_once('\n').unwrap_or_default();
        let matches = find_all(text, &self.searched);
        let mut current = None;
        for step in std::mem::take(&mut self.steps) {
            let position = self
                .position
                .unwrap_or_else(|| on_screen.parse().unwrap_or(0));
            current = choose(&matches, position, self.position.is_some(), step);
            if let Some(index) = current {
                self.position = Some(matches[index].start);
            }
        }
        if let Some(index) = current {
            let found = &matches[index];
            let script = format!("{SELECT}({}, {}); null", found.start, found.end);
            self.webview.evaluate_javascript(script, |_| {});
            self.is_selected = true;
        } else if std::mem::take(&mut self.is_selected) {
            let script = "getSelection().removeAllRanges()";
            self.webview.evaluate_javascript(script, |_| {});
        }
        self.result = Some(FindResult {
            current: current.map_or(0, |index| index + 1),
            total: matches.len(),
        });
    }
}
