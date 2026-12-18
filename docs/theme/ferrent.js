// Offer only the two themes that ferrent.css defines, under plain names.
for (const id of ['rust', 'coal', 'ayu']) {
    document.getElementById('mdbook-theme-' + id)?.closest('li').remove();
}
const dark = document.getElementById('mdbook-theme-navy');
if (dark) dark.textContent = 'Dark';
