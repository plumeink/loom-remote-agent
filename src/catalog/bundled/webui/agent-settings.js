// All panels edit the same Agent revision. Panels that need a catalog load
// it on first visit and retain their controls until the dialog closes.
'use strict';
window.LoomAgentSettings = function({agent, actor, client, node, read, initial = 'profile', time, access}) {
  const element = node('div', 'agent-settings');
  const navigation = node('div', 'as-nav');
  navigation.setAttribute('role', 'tablist');
  navigation.setAttribute('aria-label', 'Agent 设置');
  const content = node('div', 'as-content');
  element.append(navigation, content);
  const tabs = new Map();
  const leaf = node('span', 'as-leaf');
  leaf.setAttribute('aria-hidden', 'true');
  const button = (text, action, cls = 'desk-link') => {
    const control = node('button', cls, text);
    control.type = 'button';
    control.addEventListener('click', action);
    return control;
  };
  function input(name, value = '', tag = 'input') {
    const field = node(tag);
    field.name = name;
    field.value = value;
    return field;
  }
  function field(title, control, hint) {
    const label = node('label', 'as-field');
    label.append(node('span', '', title), control);
    if (hint) label.append(node('small', '', hint));
    return label;
  }
  function option(parent, name, title, checked, hint, value = '') {
    const row = node('label', 'agent-tool-option');
    const copy = node('span', 'agent-tool-copy');
    const control = input(name, value);
    control.type = 'checkbox';
    control.checked = checked;
    control.setAttribute('aria-label', title);
    copy.append(node('strong', '', title), node('small', '', hint));
    row.append(control, copy);
    parent.append(row);
    return control;
  }

  function profile() {
    const box = node('div', 'appearance-layout');
    const card = node('figure', 'appearance-card');
    const fields = node('div', 'appearance-fields');
    const preview = client.agentAvatar(agent);
    const original = preview.dataset.portrait;
    const name = input('name', agent.name || '');
    const originalName = name.value;
    name.placeholder = agent.id;
    name.autocomplete = 'off';
    const top = node('div', 'appearance-identity');
    top.append(preview, field('名称', name));
    const description = input('description', agent.description || '', 'textarea');
    description.rows = 3;
    description.placeholder = '这个 Agent 擅长做什么？';
    const portraits = node('div', 'appearance-picker');
    client.avatarOptions(card, portraits, preview, original);
    const originalDescription = description.value;
    fields.append(top, portraits, field('描述', description), node('small', 'as-id', 'Agent ID · ' + agent.id));
    box.append(card, fields);
    return {element:box, apply(patch) {
      if (name.value !== originalName) patch.name = name.value.trim();
      if (description.value !== originalDescription) patch.description = description.value;
      if (preview.dataset.portrait !== original)
        patch.webui = {...agent.webui, avatar:{...agent.webui?.avatar, preset:preview.dataset.portrait}};
    }};
  }

  function prompt() {
    const box = node('div', 'as-prompt');
    // Only legacy definitions store owner text in system_prompt. New definitions
    // expose the composed text there for compatibility.
    const instructions = agent.instructions || {owner:agent.system_prompt};
    const text = input('system_prompt', instructions.owner ?? '', 'textarea');
    const self = input('self_prompt', instructions.self ?? '', 'textarea');
    const originalSelf = self.value;
    const original = text.value;
    let inherited = instructions.owner == null;
    text.setAttribute('aria-label', '所有者指令');
    self.setAttribute('aria-label', 'Agent 自写指令');
    self.placeholder = '记录这个 Agent 自己总结的工作方法。';
    const bar = node('div', 'as-prompt-bar');
    const status = node('span');
    function clear(useDefault) {
      inherited = useDefault;
      text.value = '';
      update();
    }
    const blank = button('留空', () => clear(false));
    const reset = button('恢复默认', () => clear(true));
    const update = () => {
      reset.disabled = inherited;
      blank.disabled = !inherited && !text.value;
      status.textContent = inherited ? '使用宿主默认提示词' :
        text.value ? '自定义 · ' + Array.from(text.value).length + ' 字' : '所有者指令已留空';
      text.placeholder = inherited ? '输入内容即可自定义所有者指令。' : '留空将不使用所有者指令。';
    };
    text.addEventListener('input', () => { inherited = false; update(); });
    update();
    const actions = node('div', 'as-prompt-actions');
    actions.append(blank, reset);
    bar.append(status, actions);
    const refresh = option(box, 'refresh_instructions', '同步到进行中的运行', true,
      '保留历史消息，下次调用模型时追加新指令。取消勾选后，仅对新运行生效。');
    box.append(node('h4', '', '所有者指令'), bar, text, node('small', '', 'Agent 无权自行修改此部分。'),
      node('h4', '', 'Agent 自写指令'), self,
      node('small', '', '可在「自我管理」中允许 Agent 维护这部分内容。'));
    if (actor.owner === agent.owner) {
      const history = node('details', 'as-history');
      history.append(node('summary', '', '查看提示词历史'));
      const body = node('div', 'as-history-body');
      history.append(body);
      let loading = false;
      async function loadHistory() {
        if (!history.open || loading) return;
        loading = true;
        body.textContent = '正在读取历史…';
        try {
          const events = await read('events?type=agent.system_prompt_updated&agent_id=' + encodeURIComponent(agent.id));
          const versions = events.filter(e => e.agent_id === agent.id && e.type === 'agent.system_prompt_updated' &&
            typeof e.content === 'string').reverse();
          if (!versions.length) { body.textContent = '还没有提示词记录。'; return; }
          const select = node('select');
          select.setAttribute('aria-label', '提示词版本');
          versions.forEach((e, i) => select.add(new Option(time(e.created_at) + (i ? ' · ' + i + ' 次修改前' : ' · 最近一次'), String(i))));
          const preview = node('pre');
          const show = () => {
            const version = versions[select.selectedIndex];
            preview.textContent = version.instructions ?
              '所有者指令\n' + (version.instructions.owner ?? '（宿主默认）') +
                '\n\nAgent 自写指令\n' + (version.instructions.self || '（空）') :
              version.content || '（空提示词）';
          };
          select.addEventListener('change', show);
          show();
          const restore = button('载入编辑框', () => {
            const version = versions[select.selectedIndex];
            const parts = version.instructions || {owner:version.content};
            text.value = parts.owner ?? '';
            self.value = parts.self ?? '';
            inherited = parts.owner == null;
            update();
            history.open = false;
            text.focus();
          }, 'desk-button');
          body.replaceChildren(select, restore, preview);
        } catch (error) {
          loading = false;
          body.replaceChildren(node('span', '', error.message), button('重试', loadHistory));
        }
      }
      history.addEventListener('toggle', loadHistory);
      box.append(history);
    }
    return {element:box, apply(patch) {
      const changes = {};
      if (inherited !== (instructions.owner == null) || text.value !== original)
        changes.owner = inherited ? null : text.value;
      if (self.value !== originalSelf) changes.self = self.value;
      if (!Object.keys(changes).length) return;
      patch.instructions = changes;
      if (refresh.checked) patch.refresh_context = {scopes:['instructions']};
    }};
  }

  function selfManagement() {
    const box = node('div', 'as-self');
    const policy = agent.self_management || {};
    const defaults = [
      ['instructions.self', '自写指令', '记录工作方法，可通过 refresh_context 刷新当前运行的指令。'],
      ['description', '描述', '更新自己的用途说明。'],
      ['tools', '工具和工具集', '只能选用已获授权的工具。'],
      ['default_selection', '默认能力', '仅影响新会话。'],
      ['extensions', 'Agent 级插件配置', '仅限插件允许此 Agent 修改的配置。'],
    ];
    const extra = [
      ['name', '名称'], ['avatar', '头像'], ['model', '模型'], ['inference', '推理参数'],
      ['matter.routing', '事项路由', agent.matter?.main_id
        ? '仅允许指定的主 Matter 预览、修改和还原本 Agent 的接待规则。'
        : '需由所有者指定主 Matter 后才能生效。其他会话无权改写接待规则。'],
    ];
    const useDefaults = !policy.fields || (!policy.enabled && !policy.fields.length);
    const original = new Set(useDefaults ? defaults.map(([id]) => id) : policy.fields);
    const enabled = option(box, 'self_management.enabled', '允许 Agent 修改自己的配置', policy.enabled === true,
      '关闭后仍可查看自己。所有者指令、授权范围和本页设置始终由你控制。');
    const choices = [];
    const fieldsBox = node('div');
    for (const [title, fields] of [['可修改的内容', defaults], ['额外开放', extra]]) {
      const group = node('div', 'agent-tools-group');
      group.append(node('h4', '', title));
      for (const [id, name, hint] of fields)
        choices.push(option(group, 'self_management.' + id, name, original.has(id), hint, id));
      fieldsBox.append(group);
    }
    const sync = () => { fieldsBox.hidden = !enabled.checked; };
    enabled.addEventListener('change', sync);
    sync();
    box.append(fieldsBox, node('small', 'as-id', '当前修订 · ' + agent.revision));
    return {element:box, apply(patch) {
      const fields = choices.filter(item => item.checked).map(item => item.value);
      if (enabled.checked === (policy.enabled === true) &&
          choices.every(item => item.checked === original.has(item.value))) return;
      if (enabled.checked && !fields.length) throw Error('请至少选择一个可修改的字段，或关闭自我修改。');
      patch.self_management = {enabled:enabled.checked, fields};
    }};
  }

  async function model() {
    const models = await read('models');
    const box = node('div', 'as-model');
    const current = (typeof agent.model === 'string' ? agent.model : agent.model?.default) || '';
    const route = input('model', '', 'select');
    route.add(new Option('继承宿主默认模型', ''));
    for (const m of models) route.add(new Option(m.id === m.model || !m.model ? m.id : m.id + ' · ' + m.model, m.id));
    if (current && !models.some(m => m.id === current)) route.add(new Option(current + '（未列出）', current));
    route.value = current;
    const fallbackIds = agent.model?.fallbacks?.join(', ') || '';
    const fallbacks = input('fallbacks', fallbackIds);
    fallbacks.placeholder = '可选，多个模型 ID 用逗号分隔';
    const limit = String(agent.max_rounds ?? '');
    const rounds = input('max_rounds', limit);
    rounds.inputMode = 'numeric';
    rounds.placeholder = '不额外限制';
    box.append(field('默认模型', route), field('备用模型', fallbacks, '主模型不可用时，按填写顺序尝试。'),
      field('每次运行的轮数上限', rounds, '留空不额外限制，仍受宿主和目标设置约束。'));
    return {element:box, apply(patch) {
      if (route.value !== current || fallbacks.value !== fallbackIds) {
        patch.model = {...(typeof agent.model === 'object' ? agent.model : {}),
          default:route.value || null, fallbacks:fallbacks.value.split(/[,，]/).map(v => v.trim()).filter(Boolean)};
      }
      const value = rounds.value.trim();
      if (value !== limit) {
        if (value && (!/^[1-9]\d*$/.test(value) || !Number.isSafeInteger(Number(value))))
          throw Error('运行轮数上限请填写正整数，或留空。');
        patch.max_rounds = value ? Number(value) : null;
      }
    }};
  }

  function tab(id, label, shortLabel, iconPath, build) {
    const link = button('', () => show(id), 'as-tab');
    link.setAttribute('aria-label', label);
    link.append(node('span', 'as-full', label), node('span', 'as-short', shortLabel));
    const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    icon.setAttribute('viewBox', '0 0 24 24');
    icon.setAttribute('aria-hidden', 'true');
    const path = document.createElementNS(icon.namespaceURI, 'path');
    path.setAttribute('d', iconPath);
    icon.append(path);
    link.prepend(icon);
    link.id = 'as-tab-' + id;
    link.setAttribute('role', 'tab');
    const panel = node('section', 'as-panel');
    panel.id = 'as-panel-' + id;
    panel.setAttribute('role', 'tabpanel');
    panel.setAttribute('aria-labelledby', link.id);
    link.setAttribute('aria-controls', panel.id);
    const body = node('div', 'as-panel-body');
    panel.append(node('h3', '', label), body);
    navigation.append(link);
    content.append(panel);
    tabs.set(id, {link, panel, body, build});
  }
  function show(id) {
    // UI Moments · Leaf Tabs. Only the highlight flips. Labels and focus stay put.
    const t = tabs.get(id);
    const move = leaf.isConnected && leaf.parentElement !== t.link &&
      matchMedia('(prefers-reduced-motion: no-preference)').matches;
    const from = move && leaf.getBoundingClientRect();
    leaf.getAnimations?.().forEach(animation => animation.cancel());
    for (const [key, t] of tabs) {
      t.link.setAttribute('aria-selected', String(key === id));
      t.link.tabIndex = key === id ? 0 : -1;
      t.panel.hidden = key !== id;
    }
    t.link.append(leaf);
    if (from) {
      const to = leaf.getBoundingClientRect();
      const dx = from.left - to.left, dy = from.top - to.top;
      const axis = Math.abs(dx) > Math.abs(dy) ? 'Y' : 'X';
      const turn = (axis === 'Y' ? dx : -dy) < 0 ? -180 : 180;
      leaf.animate?.([
        {transform:`translate(${dx}px,${dy}px) rotate${axis}(0deg)`},
        {transform:`translate(${dx / 2}px,${dy / 2}px) rotate${axis}(${turn / 2}deg) scale(1.04)`, offset:.5},
        {transform:`translate(0,0) rotate${axis}(${turn}deg)`},
      ], {duration:280, easing:'cubic-bezier(.45,.05,.25,1)'});
    }
    if (t.loaded) return;
    t.loaded = true;
    const ready = control => {
      t.control = control;
      t.body.replaceChildren(control.element);
    };
    const result = t.build();
    if (!result.then) return ready(result);
    t.body.textContent = '正在加载…';
    result.then(ready).catch(error => {
      t.loaded = false;
      t.body.replaceChildren(node('p', '', error.message), button('重新加载', () => show(id)));
    });
  }
  tab('profile', '基本信息', '资料', 'M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0M4 21v-2c0-6 16-6 16 0v2', profile);
  tab('prompt', '系统提示词', '提示词', 'M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-9l-6 3v-3a2 2 0 0 1-1-2V6a2 2 0 0 1 2-2M8 9h8m-8 4h5', prompt);
  tab('self', '自我管理', '自管', 'M12 3 4 6v5c0 5 4 8 8 10 4-2 8-5 8-10V6zM8.5 12l2.5 2.5 5-5', selfManagement);
  tab('model', '模型与运行', '模型', 'M12 2 3 7v10l9 5 9-5V7zM3 7l9 5 9-5M12 12v10', model);
  tab('tools', '工具管理', '工具', 'M4 6h7m5 0h4M4 18h3m5 0h8M16 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0M12 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0',
    () => window.LoomAgentTools({agent, admin:actor.admin, read, goToWorkspaces:() => show('workspaces')}));
  tab('workspaces', '外部能力', '能力', 'M3 7V5a1 1 0 0 1 1-1h6l2 3h8a1 1 0 0 1 1 1v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7zM3 10h18',
    () => access(agent, read));
  navigation.addEventListener('keydown', e => {
    const keys = [...tabs.keys()];
    const i = keys.findIndex(key => tabs.get(key).link === e.target);
    const index = {ArrowUp:i-1, ArrowLeft:i-1, ArrowDown:i+1, ArrowRight:i+1, Home:0, End:keys.length-1}[e.key];
    if (index == null || i < 0) return;
    e.preventDefault();
    const key = keys[(index + keys.length) % keys.length];
    show(key);
    tabs.get(key).link.focus();
  });
  show(initial);
  return {element, read() {
    const patch = {};
    for (const id of ['profile', 'prompt', 'self', 'model', 'workspaces', 'tools']) {
      try { tabs.get(id).control?.apply(patch); }
      catch (error) { show(id); throw error; }
    }
    return patch;
  }};
};
