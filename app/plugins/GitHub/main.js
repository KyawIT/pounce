// Type "gh ripgrep", or select the app "GitHub Desktop" and press Tab.
// fetch works only with the sites listed as "hosts" in plugin.json.
function search(query) {
  if (query.length < 2) return [];
  const answer = fetch("https://api.github.com/search/repositories?per_page=8&q=" + encodeURIComponent(query));
  if (!answer.ok) throw new Error("GitHub: " + answer.status);
  return answer.json().items.map(r => ({
    title: r.full_name,
    subtitle: `★ ${r.stargazers_count}  ${r.description ?? ""}`,
    open: r.html_url,
  }));
}
