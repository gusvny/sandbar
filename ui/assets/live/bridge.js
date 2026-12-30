// The page's bridge to the window. ui/src/ui/live/mac.rs injects this into every live page
// before its own scripts run; the window's side of it is Msg::LiveWheel, Msg::LiveEscape and
// the page's "typing" word (which keeps the keyboard with the page).
//
// 1. Wheel. The page scrolls itself until it reaches the edge in the wheel's direction; from
//    there the delta goes to the chat through IPC and the page does not scroll (no bounce,
//    no sticking at the edge), so nothing scrolls twice. Something under the pointer that can
//    still scroll this way counts (an inner scroller: a box with `overflow: auto|scroll` and
//    room in that direction — an element whose content merely overflows, `overflow: visible`,
//    is not a scroller and is stepped over, as WebKit does); then the document. A delta the
//    page partly takes is the page's: only a page already at its edge hands a delta on, which
//    keeps the two from both moving by the same pixels. The delta posted is the page's own
//    (`deltaY`, positive downwards, CSS pixels); the window turns it over into GPUI's (positive
//    upwards) before the chat moves by it (`live::chat_scroll`).
// 2. Escape. The page cannot give the keyboard back by itself: it says so, and the window
//    focuses the composer again.
// 3. Typing. The page says when an editable element takes the focus and when none has it any
//    more: while one has it, the window leaves the keyboard with the page wherever the pointer
//    goes; otherwise the keyboard follows the pointer out of the page (`live::hand_back`).
(function () {
  var post = function (message) {
    try { window.ipc.postMessage(JSON.stringify(message)); } catch (e) {}
  };
  var root = function () { return document.scrollingElement || document.documentElement; };
  var room = function (el, down) {
    var max = el.scrollHeight - el.clientHeight;
    if (max <= 0) return 0;
    return down ? Math.max(0, max - el.scrollTop) : Math.max(0, el.scrollTop);
  };
  var scroller = function (el) {
    var o = window.getComputedStyle(el).overflowY;
    return o === 'auto' || o === 'scroll';
  };
  var unit = function (e) {
    if (e.deltaMode === 1) return 16;
    if (e.deltaMode === 2) return root().clientHeight || 16;
    return 1;
  };
  window.addEventListener('wheel', function (e) {
    if (e.ctrlKey || !e.deltaY) return;
    var dy = e.deltaY * unit(e);
    var down = dy > 0;
    var node = e.target instanceof Element ? e.target : null;
    for (; node; node = node.parentElement) {
      if (scroller(node) && room(node, down) > 0.5) return;
    }
    if (room(root(), down) > 0.5) return;
    e.preventDefault();
    post({ t: 'wheel', dy: dy });
  }, { passive: false, capture: true });
  window.addEventListener('keydown', function (e) {
    if (e.key === 'Escape') post({ t: 'esc' });
  });
  var editable = function (el) {
    if (!el || el === document.body || el === document.documentElement) return false;
    return el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName);
  };
  var typing = function () {
    post({ t: 'typing', v: editable(document.activeElement) });
  };
  document.addEventListener('focusin', typing);
  document.addEventListener('focusout', typing);
})();
