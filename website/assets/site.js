// Points download buttons at the latest release's installer. Without JavaScript, or if the
// GitHub API is unavailable, the buttons keep their /releases/latest fallback link.
(function () {
  var buttons = document.querySelectorAll('[data-latest-installer]');
  var labels = document.querySelectorAll('[data-latest-version]');
  if (!buttons.length && !labels.length) return;
  fetch('https://api.github.com/repos/Saiful-Islam-Sakib/LucisRover/releases/latest', {
    headers: { Accept: 'application/vnd.github+json' }
  })
    .then(function (r) { return r.ok ? r.json() : Promise.reject(r.status); })
    .then(function (release) {
      var asset = (release.assets || []).filter(function (a) {
        return /^LucisRover-.+-setup\.exe$/.test(a.name);
      })[0];
      if (asset) {
        buttons.forEach(function (b) { b.href = asset.browser_download_url; });
      }
      if (release.tag_name) {
        labels.forEach(function (l) { l.textContent = release.tag_name; });
      }
    })
    .catch(function () { /* keep fallback links */ });
})();

// Opens screenshot links in an in-page viewer; without JavaScript they open the image directly.
(function () {
  var links = document.querySelectorAll('.shot a, .gallery a');
  if (!links.length) return;
  var box = document.createElement('div');
  box.className = 'lightbox';
  box.setAttribute('role', 'dialog');
  box.setAttribute('aria-modal', 'true');
  box.setAttribute('aria-label', 'Screenshot viewer');
  box.innerHTML = '<button type="button" aria-label="Close">×</button><img alt=""><p></p>';
  document.body.appendChild(box);
  var img = box.querySelector('img');
  var caption = box.querySelector('p');
  var close = box.querySelector('button');
  var opener = null;
  function hide() {
    box.classList.remove('open');
    img.removeAttribute('src');
    if (opener) opener.focus();
  }
  links.forEach(function (a) {
    a.addEventListener('click', function (e) {
      if (e.ctrlKey || e.metaKey || e.shiftKey || e.button !== 0) return;
      e.preventDefault();
      opener = a;
      var thumb = a.querySelector('img');
      var fig = a.closest('figure');
      var cap = fig && fig.querySelector('figcaption');
      img.src = a.getAttribute('href');
      img.alt = thumb ? thumb.alt : '';
      caption.textContent = cap ? cap.textContent : img.alt;
      box.classList.add('open');
      close.focus();
    });
  });
  box.addEventListener('click', function (e) { if (e.target !== img) hide(); });
  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape' && box.classList.contains('open')) hide();
  });
})();

// Highlights the in-page navigation entry for the chapter being read.
(function () {
  var nav = document.querySelector('.subnav');
  if (!nav) return;
  var strip = nav.querySelector('.wrap');
  // The strip scrolls without a visible scrollbar; fades show which edges have more chips.
  function updateFades() {
    var max = strip.scrollWidth - strip.clientWidth;
    strip.classList.toggle('fade-left', strip.scrollLeft > 2);
    strip.classList.toggle('fade-right', max > 2 && strip.scrollLeft < max - 2);
  }
  strip.addEventListener('scroll', updateFades, { passive: true });
  window.addEventListener('resize', updateFades);
  strip.addEventListener('wheel', function (e) {
    if (strip.scrollWidth <= strip.clientWidth || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
    e.preventDefault();
    strip.scrollLeft += e.deltaY;
  }, { passive: false });
  updateFades();
  if (!('IntersectionObserver' in window)) return;
  var items = {};
  nav.querySelectorAll('a[href^="#"]').forEach(function (a) { items[a.getAttribute('href').slice(1)] = a; });
  var observer = new IntersectionObserver(function (entries) {
    entries.forEach(function (entry) {
      if (!entry.isIntersecting) return;
      Object.keys(items).forEach(function (id) { items[id].classList.toggle('active', id === entry.target.id); });
      var current = items[entry.target.id];
      // Scroll only the chip strip, never the page.
      if (current && strip.scrollWidth > strip.clientWidth) {
        var left = current.offsetLeft;
        var target = left - (strip.clientWidth - current.offsetWidth) / 2;
        strip.scrollTo({ left: Math.max(0, target), behavior: 'smooth' });
      }
    });
  }, { rootMargin: '-40% 0px -55% 0px' });
  Object.keys(items).forEach(function (id) {
    var section = document.getElementById(id);
    if (section) observer.observe(section);
  });
})();
