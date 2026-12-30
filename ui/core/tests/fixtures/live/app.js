// The live fixture's script: loaded through <script src>, it writes the document title
// into the page so a manual check can see that JavaScript ran inside the chat, and fills
// the page with enough text that the wheel can scroll it to its end (where the rest of
// a wheel goes to the chat).
(function () {
  var title = document.title;
  var h = document.getElementById('title');
  if (h) h.textContent = title;
  var f = document.getElementById('foot');
  if (f) f.textContent = 'Document title: ' + title;
  var long = document.querySelector('.long');
  if (long) {
    for (var i = 1; i <= 80; i++) {
      var p = document.createElement('p');
      p.className = 'fill';
      p.textContent = 'Paragraph ' + i + ' of the live fixture: the page scrolls inside its block, and the chat moves only once this page has reached its end.';
      long.appendChild(p);
    }
    var end = document.createElement('p');
    end.id = 'end';
    end.textContent = 'End of the page. Keep scrolling: the chat continues below.';
    long.appendChild(end);
  }
})();
