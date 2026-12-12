'use strict';

// Agent bindings select tools. The catalog and the Agent's grants determine
// which of those bindings actually work. Editing a binding never grants access.
window.LoomAgentTools = async function({agent, admin, read, goToWorkspaces}) {
  const node = (tag, cls, text) => {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text) el.textContent = text;
    return el;
  };
  const button = (title, cls = '') => {
    const b = node('button', cls, title);
    b.type = 'button';
    return b;
  };
  const path = 'agents/' + encodeURIComponent(agent.id);
  const [effective, options, services] = await Promise.all([
    read(path + '/tools'),
    admin ? Promise.all([read('catalog/toolsets'), read('catalog/tools')]).then(
      ([toolsets, tools]) => ({toolsets, tools})) : read(path + '/tool-options'),
    admin ? [] : read(path + '/oi-services'),
  ]);
  const {toolsets:sets, tools} = options;
  const live = new Map(effective.map(tool => [tool.id, tool]));
  const catalog = new Map([...effective, ...tools].map(tool => [tool.id, tool]));
  const groups = new Map(sets.map(set => [set.id, set]));
  // The host injects these tools from the Agent's self-management policy.
  // They remain visible in the effective list, with no second grant switch.
  const automatic = new Set(groups.get('loom.self')?.members || []);
  // Only individual ordinary OI members can be bound here. Service-level
  // bindings and managed workspace tools have their own access editor.
  const oiSets = new Set(services.map(s => s.id));
  const managed = new Set();
  for (const s of sets) {
    if (s.source !== 'oi') continue;
    oiSets.add(s.id);
    if (s.kind === 'manager' || s.kind === 'host-manager' || s.kind === 'workspace' || s.workspaces)
      for (const id of s.members || []) managed.add(id);
  }
  for (const t of catalog.values()) {
    if (t.source !== 'oi') continue;
    if (t.toolset) oiSets.add(t.toolset);
    if (t.binding?.managed || t.binding?.manager || t.binding?.host_manager) managed.add(t.id);
  }

  const kinds = {toolset:'工具集', tool:'工具'};
  const sources = {builtin:'内置', plugin:'插件', home:'本地', mcp:'MCP', oi:'OI'};
  const bindingId = (binding, kind) => typeof binding === 'string' ?
    (kind === 'tool' ? binding : undefined) : binding?.[kind];
  const initial = new Set();
  const rows = [];
  for (const [kind, entries] of [['toolset', groups], ['tool', catalog]]) {
    const ids = new Set();
    for (const binding of agent.tools || []) {
      const id = bindingId(binding, kind);
      if (!id) continue;
      initial.add(kind + ':' + id);
      ids.add(id);
    }
    for (const id of entries.keys()) ids.add(id);
    for (const id of ids) {
      if (kind === 'toolset' ? oiSets.has(id) : managed.has(id)) continue;
      if (kind === 'toolset' && id === 'loom.self') continue;
      const item = entries.get(id);
      const source = item ? sources[item.source] || item.source : '目录未列出';
      const description = [source, item?.description !== id && item?.description].filter(Boolean).join(' · ');
      const terms = [id, description, item?.model_name, ...(item?.members || [])].join(' ').toLowerCase();
      rows.push({kind, id, key:kind + ':' + id, description, terms, item});
    }
  }

  const selected = new Set(initial);
  const element = node('div', 'agent-tools');
  const intro = node('div', 'agent-tools-intro');
  const explanation = node('p');
  const workspaces = button('工作区与服务', 'desk-link');
  workspaces.addEventListener('click', () => goToWorkspaces());
  intro.append(explanation, workspaces);
  const controls = node('div', 'agent-tools-controls');
  const search = node('input');
  search.type = 'search';
  search.placeholder = '搜索工具集和工具';
  search.setAttribute('aria-label', search.placeholder);
  const filters = node('div', 'agent-tools-filters');
  let filter = 'all';
  for (const [value, title] of [['all','全部'], ['bound','已绑定'], ['live','已生效']]) {
    const b = button(title);
    b.dataset.filter = value;
    filters.append(b);
  }
  controls.append(search, filters);
  const list = node('div', 'agent-tools-list');
  const extra = node('details', 'agent-tool-extra');
  const ids = node('input');
  ids.type = 'text';
  ids.name = 'extra';
  ids.placeholder = '多个工具集 ID 用逗号分隔';
  ids.setAttribute('aria-label', '其他已知工具集 ID');
  extra.append(node('summary', '', '按 ID 添加工具集'), ids);
  element.append(intro, controls, list, extra);

  function render() {
    const query = search.value.trim().toLowerCase();
    const checking = filter === 'live';
    for (const b of filters.children) b.setAttribute('aria-pressed', String(b.dataset.filter === filter));
    explanation.textContent = checking ?
      '这里显示已保存配置下实际可用的工具。具体会话还会受工作区和服务选择影响。' :
      '按授权绑定工具集或单个工具。工具和 Skill 变更从下次运行生效，Agent 可调用 refresh_context 刷新当前运行。';
    extra.hidden = checking;
    const sections = new Map();
    for (const row of rows) {
      const {kind, id, key, item} = row;
      const bound = selected.has(key);
      if (!checking && kind === 'tool' && (automatic.has(id) || id.startsWith('self.') || id === 'context.preview')) continue;
      if (!row.terms.includes(query) || (filter === 'bound' && !bound)) continue;
      if (checking && (kind !== 'tool' || !live.has(id))) continue;
      if (!sections.has(kind)) {
        const group = node('section', 'agent-tools-group');
        group.append(node('h4', '', kind === 'toolset' ? '工具集' : checking ? '已生效的工具' : '单个工具'));
        sections.set(kind, group);
      }
      const line = node(checking ? 'div' : 'label', 'agent-tool-option');
      line.dataset.kind = kind;
      line.dataset.id = id;
      if (!checking) {
        const box = node('input');
        box.type = 'checkbox';
        box.checked = bound;
        box.setAttribute('aria-label', kinds[kind] + ' · ' + id);
        line.append(box);
      }
      const copy = node('span', 'agent-tool-copy');
      const summary = node('small', '', row.description);
      if (item?.members?.length) {
        const members = item.members.slice(0, 3).join('、') + (item.members.length > 3 ? '…' : '');
        summary.textContent = [row.description, members].filter(Boolean).join(' · ');
        summary.title = item.members.join('、');
      }
      copy.append(node('strong', '', id), summary);
      line.append(copy);
      const status = checking ? (live.get(id).direct ? '原生 + Code Mode' : 'Code Mode') :
        kind === 'toolset' && item?.members ? item.members.length + ' 项' :
          kind === 'tool' && live.has(id) ? '已生效' : '';
      if (status) line.append(node('span', 'agent-tool-state', status));
      sections.get(kind).append(line);
    }
    list.replaceChildren(...sections.values());
    if (!sections.size) list.append(node('p', 'agent-tools-empty',
      query ? '没有匹配的工具集或工具' : checking ? '暂无已生效的工具' : '暂无工具绑定'));
  }
  search.addEventListener('input', render);
  filters.addEventListener('click', event => {
    const b = event.target.closest('button[data-filter]');
    if (!b) return;
    filter = b.dataset.filter;
    render();
  });
  list.addEventListener('change', event => {
    const line = event.target.closest('.agent-tool-option');
    if (!line) return;
    const key = line.dataset.kind + ':' + line.dataset.id;
    if (event.target.checked) selected.add(key);
    else selected.delete(key);
    if (filter === 'bound' && !event.target.checked) {
      // Keep the rest of the list in place when a binding is removed.
      line.hidden = true;
      const group = line.parentElement;
      group.hidden = !group.querySelector('input:checked');
      if (!list.querySelector('input:checked'))
        list.append(node('p', 'agent-tools-empty', search.value.trim() ? '没有匹配的工具集或工具' : '暂无工具绑定'));
    }
  });
  element.addEventListener('keydown', event => {
    if (event.key === 'Enter' && (event.target === search || event.target === ids)) event.preventDefault();
  });
  render();

  function apply(patch) {
    const wanted = new Set(selected);
    for (const id of ids.value.split(/[,，]/).map(v => v.trim()).filter(Boolean)) {
      if (id === 'loom.self') throw Error('内置自我管理工具由宿主提供，请在「自我管理」中调整。');
      if (oiSets.has(id)) throw Error('请在「工作区与服务」中设置 OI 服务 ' + id);
      wanted.add('toolset:' + id);
    }
    const added = [...wanted].filter(key => !initial.has(key));
    const removed = new Set([...initial].filter(key => !wanted.has(key)));
    if (!added.length && !removed.size) return;
    // Another tab can already have changed OI bindings in the same patch.
    // Leave all unrelated entries, including older string bindings, intact.
    const bindings = [];
    for (const binding of patch.tools ?? agent.tools ?? []) {
      const tool = bindingId(binding, 'tool'), set = bindingId(binding, 'toolset');
      const dropTool = tool && removed.has('tool:' + tool);
      const dropSet = set && removed.has('toolset:' + set);
      if (!dropTool && !dropSet) bindings.push(binding);
      else if (tool && set && dropTool !== dropSet) {
        // The host accepts an object carrying both selections.
        const remaining = {...binding};
        delete remaining[dropTool ? 'tool' : 'toolset'];
        bindings.push(remaining);
      }
    }
    for (const key of added) {
      const split = key.indexOf(':');
      const kind = key.slice(0, split), id = key.slice(split + 1);
      if (!bindings.some(binding => bindingId(binding, kind) === id)) bindings.push({[kind]:id});
    }
    patch.tools = bindings;
  }
  return {element, apply};
};
