// The WebUI owns the artwork. Only the selected portrait key belongs to the Agent.
window.LoomAppearance = (() => {
  'use strict';
  const characters = [
    {id:'cat', name:'线条猫', title:'Thread Cat'},
    {id:'dog', name:'线条狗', title:'Thread Dog'},
    {id:'sheep', name:'线条羊', title:'Thread Sheep'},
    {id:'lion', name:'线条狮子', title:'Thread Lion'},
  ];
  const styles = [
    {id:'anime', name:'二次元', detail:'带帽领'},
    {id:'bean', name:'豆豆眼', detail:'纯头像'},
  ];
  const portraits = styles.flatMap(style => characters.map(character => ({
    key:'thread-' + character.id + '-' + style.id, character, style,
  })));
  const defaultKey = portraits[0].key;

  function portraitFor(agent) {
    if (!agent) return defaultKey;
    const saved = agent.webui?.avatar?.preset;
    if (portraits.some(p => p.key === saved)) return saved;
    if (saved === 'original') return defaultKey;
    // Give older presets and unconfigured Agents a stable replacement without
    // updating their revision just because somebody opened the WebUI.
    const legacy = typeof saved === 'string' && /^(?:studio|moods|seasons)-[0-3]$/.test(saved);
    let hash = 0;
    for (const char of legacy ? saved : agent.id) hash = (Math.imul(hash, 31) + char.codePointAt(0)) >>> 0;
    return portraits[((hash ^ (hash >>> 16)) >>> 0) % portraits.length].key;
  }

  function setPortrait(target, key) {
    if (target.dataset.portrait === key) return;
    const img = new Image();
    img.alt = '';
    img.src = key + '.webp';
    target.dataset.portrait = key;
    target.replaceChildren(img);
  }

  function agentAvatar(agent) {
    const avatar = document.createElement('span');
    avatar.className = 'agent-avatar';
    avatar.setAttribute('aria-hidden', 'true');
    setPortrait(avatar, portraitFor(agent));
    return avatar;
  }

  function avatarOptions(card, options, preview, initial = defaultKey) {
    const art = new Image();
    const caption = document.createElement('figcaption');
    const name = document.createElement('strong');
    const title = document.createElement('span');
    title.lang = 'en';
    caption.append(name, title);
    card.replaceChildren(art, caption);
    function select({key, character}) {
      if (preview) setPortrait(preview, key);
      const src = 'thread-' + character.id + '-full.webp';
      if (art.getAttribute('src') === src) return;
      card.dataset.character = character.id;
      art.alt = character.name + '全身立绘';
      art.src = src;
      name.textContent = character.name;
      title.textContent = character.title;
    }

    options.replaceChildren();
    options.setAttribute('role', 'radiogroup');
    options.setAttribute('aria-label', '选择头像');
    function heading(text) {
      const label = document.createElement('span');
      label.textContent = text;
      label.setAttribute('aria-hidden', 'true');
      options.append(label);
    }
    heading('头像');
    for (const item of characters) heading(item.name);
    for (const portrait of portraits) {
      const {key, character, style} = portrait;
      if (character === characters[0]) heading(style.name);
      const label = document.createElement('label');
      label.title = character.name + ' · ' + style.name + '（' + style.detail + '）';
      const input = document.createElement('input');
      input.type = 'radio';
      input.name = 'portrait';
      input.value = key;
      input.setAttribute('aria-label', label.title);
      input.defaultChecked = key === initial;
      input.addEventListener('change', () => select(portrait));
      const avatar = document.createElement('span');
      avatar.className = 'agent-avatar';
      setPortrait(avatar, key);
      label.append(input, avatar);
      options.append(label);
      if (input.checked) select(portrait);
    }
  }

  // Suggest a distinct face in multi-agent conversations. Explicit choices always win.
  function nextPortrait(agents) {
    const used = new Set(agents.map(portraitFor));
    return portraits.find(p => !used.has(p.key))?.key || defaultKey;
  }
  return {portraitFor, agentAvatar, avatarOptions, nextPortrait,
    setAvatar(target, agent) { setPortrait(target, portraitFor(agent)); }};
})();
