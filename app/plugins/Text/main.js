// Type "text Hello world". This plugin needs nothing but the text itself.
function search(query) {
  if (!query) return [];
  const german = language === "de";
  const words = query.split(/\s+/).filter(Boolean).length;
  const item = (title, name) => ({ title, subtitle: name, copy: title });
  return [
    item(query.toUpperCase(), german ? "Großbuchstaben" : "Upper case"),
    item(query.toLowerCase(), german ? "Kleinbuchstaben" : "Lower case"),
    item([...query].reverse().join(""), german ? "Rückwärts" : "Reversed"),
    item(String([...query].length), german ? `Zeichen, ${words} Wörter` : `characters, ${words} words`),
  ];
}
