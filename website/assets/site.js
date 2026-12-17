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
