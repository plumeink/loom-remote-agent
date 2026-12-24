/* Workspace views use the same authenticated client as the conversation. */
window.createLoomDesk = function createLoomDesk(client) {
  'use strict';
  const byId = (id) => document.getElementById(id);
  const panel = byId('desk-panel');
  const nav = byId('desk-nav');
  const editor = byId('desk-dialog');
  const eid = encodeURIComponent;
  const label = {
    overview: '总览',
    sessions: '会话列表',
    agents: 'Agent',
    plugins: '插件',
    oi: 'OI 连接',
    routes: '模型路由',
    discover: '发现应用',
    devices: '我的设备',
    workspaces: '设备与工作区',
    tools: '工具目录',
    sets: '工具集',
    connections: '连接',
    runs: '运行',
    events: '事件',
    dispatches: '调度',
    host: '宿主',
    session: '会话详情',
    toolcall: '工具调用',
    modelcall: '模型调用',
    eventDelivery: '投递',
    reply: '回复',
    agentTool: 'Agent 工具',
  };
  const adminSections = new Set([
    'plugins', 'oi', 'routes', 'workspaces', 'discover', 'devices', 'sets', 'connections',
  ]);
  const detailSections = new Set(['session', 'agentTool', 'modelcall', 'toolcall', 'eventDelivery', 'reply']);
  let identity = null;
  let paths = {};
  let current = null;
  let revision = 0;
  let reader = null;
  let sequence = [];
  let lastFocus = null;
  const node = (tag, cls, text) => {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined && text !== null) n.textContent = String(text);
    return n;
  };
  const print = (value) => (typeof value === 'string' ? value : JSON.stringify(value, null, 2));
  function button(title, action, cls = 'desk-button') {
    const b = node('button', cls, title);
    b.type = 'button';
    b.addEventListener('click', async () => {
      if (b.disabled) return;
      b.disabled = true;
      try {
        await action();
      } catch (e) {
        if (b.isConnected) notice(e.message, true);
      } finally {
        b.disabled = false;
      }
    });
    return b;
  }
  function notice(text, error = false) {
    const out = byId('desk-status');
    out.textContent = text;
    out.classList.toggle('error', error);
  }
  const permitted = (path, method = 'get') => !!paths['/api/' + path]?.[method];
  function time(value) {
    if (!value) return '—';
    const d = new Date(typeof value === 'number' && value < 1e12 ? value * 1000 : value);
    return Number.isNaN(d.getTime()) ? String(value) : d.toLocaleString('zh-CN', { hour12: false });
  }
  function group(title, ...children) {
    const box = node('section', 'desk-group');
    if (title) box.append(node('h3', '', title));
    box.append(...children.filter(Boolean));
    return box;
  }
  function data(title, value, opened = false) {
    const box = node('details', 'desk-data');
    box.open = opened;
    box.append(node('summary', '', title));
    const render = () => {
      if (box.open && box.childElementCount === 1) box.append(node('pre', '', print(value) ?? '—'));
    };
    box.addEventListener('toggle', render);
    render();
    return box;
  }
  function imageBlock(part) {
    const mime = part?.mimeType || part?.mime_type;
    if (
      part?.type !== 'image' ||
      !['image/png', 'image/jpeg', 'image/gif', 'image/webp'].includes(mime) ||
      typeof part.data !== 'string' ||
      !part.data
    )
      return null;
    const img = node('img', 'desk-inline-image');
    img.loading = 'lazy';
    img.alt = '工具返回的图片';
    img.src = 'data:' + mime + ';base64,' + part.data;
    return img;
  }
  function facts(entries) {
    const dl = node('dl', 'desk-facts');
    entries
      .filter(([, v]) => v !== undefined && v !== null && v !== '')
      .forEach(([k, v]) => {
        dl.append(node('dt', '', k), node('dd', '', typeof v === 'object' ? print(v) : v));
      });
    return dl;
  }
  function controls(...buttons) {
    const bar = node('div', 'desk-controls');
    bar.append(...buttons.filter(Boolean));
    return bar;
  }
  function link(title, section, id) {
    return button(title, () => open(section, id), 'desk-link');
  }
  const stateNames = {
    completed: '已完成',
    running: '运行中',
    failed: '失败',
    queued: '排队中',
    waiting: '等待中',
    awaiting_approval: '等待审批',
    pending_approval: '等待审批',
    cancelled: '已取消',
    accepted: '已受理',
    waiting_delivery: '等待交付',
  };
  const stateTitle = (s) => stateNames[s] || s || '';
  function list(rows, describe, empty = '暂无记录') {
    const box = node('div', 'desk-collection');
    if (!rows.length) {
      box.append(node('p', 'desk-empty', empty));
      return box;
    }
    const search = node('input', 'desk-search');
    search.type = 'search';
    search.placeholder = '筛选当前列表';
    search.setAttribute('aria-label', '筛选当前列表');
    const all = rows.map(describe);
    const results = node('div', 'desk-rows');
    function show() {
      results.replaceChildren();
      const q = search.value.trim().toLowerCase();
      for (const item of all) {
        const [title, sub, tag, action] = item;
        if (![title, sub, tag].filter(Boolean).join(' ').toLowerCase().includes(q)) continue;
        const row = action ? button('', action, 'desk-row') : node('div', 'desk-row');
        const copy = node('span', 'desk-row-copy');
        copy.append(node('strong', '', title || '—'));
        if (sub) copy.append(node('small', '', sub));
        row.append(copy);
        if (tag) row.append(node('span', 'desk-tag', tag));
        if (action) row.append(node('span', 'desk-chevron', '›'));
        results.append(row);
      }
      if (!results.childElementCount) results.append(node('p', 'desk-empty', '未找到匹配项'));
    }
    search.addEventListener('input', show);
    show();
    if (rows.length > 3) box.append(search);
    box.append(results);
    return box;
  }
  function reset() {
    sequence = [];
    close({ silent: true });
    dismiss();
    connect(null);
  }
  function close({ silent = false } = {}) {
    ++revision;
    reader?.abort();
    current = null;
    panel.hidden = true;
    document.body.classList.remove('in-desk');
    byId('desk-content').replaceChildren();
    nav.querySelector('[aria-current]')?.removeAttribute('aria-current');
    byId('nav-chats')?.setAttribute('aria-current', 'page');
    if (!silent) client.recordChat();
    if (lastFocus?.isConnected && !document.body.classList.contains('sidebar-open'))
      lastFocus.focus({ preventScroll: true });
    lastFocus = null;
  }
  function dismiss() {
    if (editor.open) editor.close();
  }
  function connect(id, api = {}) {
    identity = id;
    paths = api.paths || {};
    const offer = byId('oi-local-offer');
    offer.replaceChildren();
    offer.hidden = true;
    if (id?.admin && permitted('oi/local')) scanLocalOi(id).catch(() => {});
    nav.replaceChildren();
    nav.dataset.connected = String(!!id);
    const groups = [
      ['', ['overview', 'chat']],
      ['运行观察', ['runs', 'events', 'dispatches']],
      ['资源管理', ['agents', 'routes', 'tools', 'plugins', 'host']],
      ...(id?.admin ? [['Loom OI', ['discover', 'devices', 'workspaces', 'oi']]] : []),
    ];
    for (const [name, sections] of groups) {
      const group = node('div', 'console-nav-group');
      if (name) group.append(node('h2', 'section-label', name));
      for (const section of sections) {
        if (adminSections.has(section) && !id?.admin) continue;
        const chat = section === 'chat';
        const action = chat ? client.showChat : () => open(section, undefined, { root: true });
        const b = button('', action, 'desk-nav-item');
        b.dataset.section = section;
        if (chat) b.id = 'nav-chats';
        const glyph = node('span', 'desk-glyph');
        glyph.setAttribute('aria-hidden', 'true');
        b.append(glyph, node('span', '', chat ? '对话' : label[section]));
        group.append(b);
      }
      nav.append(group);
    }
  }
  function field(name, title, value = '', type = 'text', options = {}) {
    return { name, title, value, type, ...options };
  }
  function credentialPairs(value) {
    const box = node('div', 'oi-credential-pairs');
    const rows = node('div', 'oi-credential-rows');
    const addRow = (service = '', ref = '') => {
      const row = node('div', 'oi-credential-row');
      const name = node('input');
      name.placeholder = 'Service 名称';
      name.setAttribute('aria-label', 'Service 名称');
      name.value = service;
      const credential = node('input');
      credential.placeholder = '凭据引用';
      credential.setAttribute('aria-label', '凭据引用');
      credential.value = ref;
      row.append(name, credential, button('移除', () => row.remove(), 'desk-link'));
      rows.append(row);
      return name;
    };
    Object.entries(value || {}).forEach(([service, ref]) => addRow(service, ref));
    box.append(rows, button('添加专用凭据', () => addRow().focus(), 'desk-link'));
    return {
      element: box,
      read() {
        const pairs = Object.create(null);
        for (const row of rows.children) {
          const [service, credential] = Array.from(row.querySelectorAll('input'), i => i.value.trim());
          if (!service && !credential) continue;
          if (!service || !credential) throw Error('请补全 Service 名称和凭据引用');
          if (Object.hasOwn(pairs, service)) throw Error('重复的 Service 名称：' + service);
          pairs[service] = credential;
        }
        return pairs;
      },
    };
  }
  function edit(title, fields, commit, submit = '保存', canSubmit = () => true) {
    const form = byId('desk-form');
    form.replaceChildren();
    editor.setAttribute('aria-label', title);
    const head = node('div', 'desk-dialog-head');
    head.append(node('h2', '', title), button('关闭', dismiss));
    form.append(head);
    const inputs = [];
    const advanced = node('details', 'desk-form-advanced');
    const advancedTitle = fields.find((f) => typeof f.advanced === 'string')?.advanced;
    advanced.append(node('summary', '', advancedTitle || '更多设置'));
    for (const f of fields) {
      const wrap = node(['pairs', 'custom'].includes(f.type) ? 'div' : 'label', 'desk-field');
      wrap.append(node('span', '', f.title));
      const section = f.advanced ? advanced : form;
      if (f.type === 'pairs' || f.type === 'custom') {
        const pairs = f.type === 'pairs' ? credentialPairs(f.value) : f.value;
        wrap.setAttribute('role', 'group');
        wrap.setAttribute('aria-label', f.title);
        wrap.append(pairs.element);
        section.append(wrap);
        inputs.push([f, pairs]);
        continue;
      }
      const wide = ['json', 'textarea', 'code', 'multiple'].includes(f.type);
      const inp = node(f.type === 'select' || f.type === 'multiple' ? 'select' : wide ? 'textarea' : 'input');
      if (f.type === 'select' || f.type === 'multiple') {
        if (f.type === 'multiple') inp.multiple = true;
        (f.options || []).forEach((o) => {
          const [v, t] = Array.isArray(o) ? o : [o, o];
          inp.add(
            new Option(
              t,
              v,
              false,
              f.type === 'multiple' ? f.value.includes(v) : String(f.value) === String(v),
            ),
          );
        });
      } else if (f.type === 'checkbox') {
        inp.type = 'checkbox';
        inp.checked = !!f.value;
      } else {
        if (inp.tagName === 'INPUT') inp.type = f.type;
        inp.value = f.type === 'json' ? JSON.stringify(f.value, null, 2) : (f.value ?? '');
        if (f.type === 'json' || f.type === 'code') inp.className = 'desk-code';
      }
      if (f.placeholder) inp.placeholder = f.placeholder;
      if (f.maxLength) inp.maxLength = f.maxLength;
      inp.name = f.name;
      inp.required = !!f.required;
      inp.disabled = !!f.disabled;
      wrap.append(inp);
      if (f.hint) wrap.append(node('small', '', f.hint));
      section.append(wrap);
      inputs.push([f, inp]);
    }
    if (advanced.childElementCount > 1) form.append(advanced);
    const err = node('p', 'desk-form-error');
    err.setAttribute('role', 'alert');
    const save = node('button', 'desk-button primary', submit);
    save.type = 'submit';
    save.disabled = !canSubmit();
    form.append(err, controls(button('取消', dismiss), save));
    const owner = identity;
    form.onsubmit = async (ev) => {
      ev.preventDefault();
      if (save.disabled || identity !== owner) return;
      const values = {};
      err.textContent = '';
      try {
        for (const [f, i] of inputs) {
          if (f.type === 'pairs' || f.type === 'custom') values[f.name] = i.read();
          else if (f.type === 'json') {
            try {
              values[f.name] = JSON.parse(i.value);
            } catch {
              throw Error(f.title + ' 的 JSON 格式有误');
            }
          } else
            values[f.name] =
              f.type === 'checkbox'
                ? i.checked
                : f.type === 'multiple'
                  ? Array.from(i.selectedOptions, (x) => x.value)
                  : i.value;
        }
        save.disabled = true;
        save.textContent = '处理中…';
        const closeOnSave = await commit(values);
        if (closeOnSave !== false && identity === owner && save.isConnected) dismiss();
      } catch (e) {
        if (save.isConnected) err.textContent = e.message;
      } finally {
        save.disabled = !canSubmit();
        save.textContent = submit;
      }
    };
    if (!editor.open) editor.showModal();
    const selectedTab = form.querySelector('[role=tab][aria-selected=true]');
    (selectedTab || form.querySelector('input:not(:disabled),select:not(:disabled),textarea:not(:disabled)'))?.focus();
    return save;
  }
  const call = (path, method = 'GET', body, key) => client.request(path, { method, body, key });
  function requestFor(actor, path, method, body) {
    if (identity !== actor) throw Error('账户已切换，请重新打开操作。');
    return call(path, method, body);
  }
  const activeRead = (path, opts = {}) => client.request(path, { signal: reader.signal, ...opts });
  const move = (section, id) => () => open(section, id);
  function packagesMenu() {
    return controls(
      link('工具', 'tools'),
      identity.admin && link('工具集', 'sets'),
      identity.admin && link('连接', 'connections'),
    );
  }
  function editThen(section, id) {
    return async () => open(section, id, { replace: true });
  }
  function viewPosition() {
    const content = byId('desk-content');
    const row = document.activeElement?.closest('#desk-content .desk-row');
    return {
      position: panel.scrollTop,
      filters: [...content.querySelectorAll('.desk-search')].map((input) => input.value),
      focusRow: row?.querySelector('strong')?.textContent,
    };
  }
  function restorePosition(state) {
    const content = byId('desk-content');
    content.querySelectorAll('.desk-search').forEach((input, index) => {
      if (!state.filters?.[index]) return;
      input.value = state.filters[index];
      input.dispatchEvent(new Event('input'));
    });
    if (state.focusRow) {
      const row = [...content.querySelectorAll('button.desk-row')].find(
        (r) => r.querySelector('strong')?.textContent === state.focusRow,
      );
      row?.focus({ preventScroll: true });
    }
    panel.scrollTop = state.position || 0;
  }
  async function open(section, id, options = {}) {
    if (!identity) {
      client.recordView(section, id);
      client.closeDrawer();
      client.signIn();
      return;
    }
    const forbidden = adminSections.has(section) && !identity.admin;
    if (forbidden || !Object.hasOwn(views, section) || (detailSections.has(section) && !id)) {
      return open('overview', undefined, { replace: true, root: true,
        message: forbidden ? '此页面需要管理员身份。' : '找不到该管控台页面。' });
    }
    const before = current;
    const refreshing = before?.section === section && before?.id === id;
    const restore = refreshing ? viewPosition() : options;
    if (options.root) sequence = [];
    else if (before && !options.replace && !refreshing)
      sequence.push({ ...before, ...viewPosition() });
    if (!before) {
      sequence = [];
      lastFocus = document.activeElement;
    }
    reader?.abort();
    reader = new AbortController();
    const turn = ++revision;
    current = { section, id };
    client.recordView(section, id, options.replace || options.fromLocation, options.fromLocation);
    client.closeDrawer();
    document.body.classList.add('in-desk');
    panel.hidden = false;
    nav.querySelector('[aria-current]')?.removeAttribute('aria-current');
    const parent =
      {
        sets: 'tools',
        connections: 'tools',
        toolcall: 'runs',
        modelcall: 'runs',
        eventDelivery: 'events',
        reply: 'events',
        session: 'runs',
        sessions: 'chat',
        agentTool: 'tools',
      }[section] || section;
    nav.querySelector('[data-section="' + parent + '"]')?.setAttribute('aria-current', 'page');
    byId('desk-back').hidden = !sequence.length && !id;
    byId('desk-title').textContent = label[section];
    byId('desk-heading').textContent = id || label[section];
    const content = byId('desk-content');
    if (!refreshing) { content.replaceChildren(); panel.scrollTop = 0; }
    content.inert = true;
    content.setAttribute('aria-busy', 'true');
    notice('');
    const pendingNotice = setTimeout(() => {
      if (turn === revision) notice('正在读取…');
    }, 200);
    try {
      const parts = await views[section](id, refreshing, {agentId:options.agentId, signal:reader.signal});
      if (turn !== revision) return;
      byId('desk-content').replaceChildren(...parts.filter(Boolean));
      content.inert = false;
      notice(options.message || options.confirmation || '', !!options.message);
      restorePosition(restore);
      if (!options.replace && !refreshing) byId('desk-heading').focus({ preventScroll: true });
    } catch (e) {
      if (turn === revision) {
        notice(e.message, true);
        content.replaceChildren(button('重新读取', editThen(section, id)));
      }
    } finally {
      clearTimeout(pendingNotice);
      if (turn === revision) { content.inert = false; content.removeAttribute('aria-busy'); }
    }
  }
  byId('desk-back').addEventListener('click', () => {
    const prev = sequence.pop();
    if (prev) open(prev.section, prev.id, { ...prev, replace: true });
    else if (current?.id) {
      const parent = { modelcall: 'runs', toolcall: 'runs', session: 'sessions',
        eventDelivery: 'events', reply: 'events', agentTool: 'tools' }[current.section];
      open(parent || current.section, undefined, { replace: true });
    }
    else close();
  });
  byId('desk-refresh').addEventListener(
    'click',
    () => current && open(current.section, current.id, { replace: true, position: panel.scrollTop }),
  );
  byId('desk-chat').addEventListener('click', client.showChat);

  const ident = (name = 'id', title = '标识', value = '') =>
    field(name, title, value, 'text', { required: true });
  function rev(item) {
    return item.revision ? { expected_revision: item.revision } : {};
  }
  function agentToolRows(tools, agent) {
    return list(
      tools,
      (t) => [
        t.id,
        t.description,
        t.source,
        identity.admin ? move('tools', t.id) : move('agentTool', JSON.stringify([agent, t.id])),
      ],
      '这个 Agent 当前没有获授的工具',
    );
  }
  async function createAgent() {
    const [templates, models] = await Promise.all([activeRead('agent-templates'), activeRead('models')]);
    const appearance = node('div', 'appearance-layout');
    const card = node('figure', 'appearance-card');
    const portraits = node('div', 'appearance-picker');
    client.avatarOptions(card, portraits);
    appearance.append(card, portraits);
    const form = [
      ident(),
      field('template', '模板', '0', 'select', {
        options: templates.map((t, i) => [String(i), t.id + ' · ' + t.source]),
      }),
      field('name', '名称'),
      field('portrait', '形象', {
        element:appearance, read:() => portraits.querySelector('input:checked').value,
      }, 'custom'),
      field('description', '描述', '', 'textarea'),
      field('model', '默认模型', '', 'select', {
        options: [['', '继承宿主默认值'], ...models.map(x => x.id)],
      }),
      field('fallbacks', '备用模型（逗号分隔）'),
      field('system_prompt', '所有者指令', '', 'textarea'),
    ];
    if (identity.admin) form.push(field('grants', '授权范围', {}, 'json'));
    edit('创建 Agent', form, async v => {
      const t = templates[Number(v.template)];
      const body = {id:v.id, template:{id:t.id, source:t.source, version:t.version}};
      body.webui = {avatar:{preset:v.portrait}};
      for (const key of ['name','description']) if (v[key]) body[key] = v[key];
      if (v.system_prompt) body.instructions = {owner:v.system_prompt};
      if (v.model || v.fallbacks.trim())
        body.model = {default:v.model || null, fallbacks:v.fallbacks.split(',').map(s => s.trim()).filter(Boolean)};
      if (identity.admin) body.grants = v.grants;
      const saved = await call('agents', 'POST', body);
      await client.reloadAgents();
      await open('agents', saved.id, {replace:true});
    });
  }

  // Chat and management share one revision, one draft and one PATCH. A slow
  // secondary panel never blocks opening the profile or editing the prompt.
  async function configureAgent(id, {initial, signal, canOpen, onSaved} = {}) {
    const actor = identity, path = 'agents/' + eid(id);
    const agent = await client.request(path, {signal});
    if (identity !== actor || signal?.aborted || editor.open || (canOpen && !canOpen())) return;
    const controller = new AbortController();
    editor.addEventListener('close', () => controller.abort(), {once:true});
    const pending = new Map();
    function read(url) {
      if (actor !== identity || controller.signal.aborted) return Promise.reject(Error('设置已关闭。'));
      if (!pending.has(url)) {
        const data = client.request(url, {signal:controller.signal}).catch(e => {
          pending.delete(url);
          throw e;
        });
        pending.set(url, data);
      }
      return pending.get(url);
    }
    const settings = window.LoomAgentSettings({
      agent, actor, client, node, read, initial, time, access:workspaceViews.access,
    });
    edit('Agent 设置 · ' + (agent.name || id), [field('patch', 'Agent 设置', settings, 'custom')], async ({patch}) => {
      if (!Object.keys(patch).length) return;
      let saved;
      try {
        saved = await requestFor(actor, path, 'PATCH', {...rev(agent), ...patch});
      } catch (e) {
        if (e.status === 409) throw Error('Agent 已在别处更新。请先复制要保留的修改，再重新打开设置。');
        throw e;
      }
      if (identity !== actor) return;
      // The refresh receipt is transient. Only retain the saved Agent definition.
      const {context_refresh, ...definition} = saved;
      await client.reloadAgents(definition);
      if (identity !== actor || signal?.aborted) return;
      const count = context_refresh?.run_count;
      const confirmation = !patch.instructions ? '' : count > 0 ?
        '指令已保存，' + count + ' 个进行中的运行将在下次调用模型时追加新指令。' :
        '指令已保存，将在新运行中生效。';
      await onSaved?.(confirmation);
    });
  }
  async function agentView(id) {
    if (!id) {
      const rows = await activeRead('agents');
      return [
        controls(button('创建 Agent', createAgent, 'desk-button primary'),
          discuss({action:'create_agent'}, '我想创建一个 Agent。请先和我确认用途，再检查可用的工具和授权。')),
        list(
          rows,
          (a) => [
            a.name || a.id,
            [a.id, a.description].filter(Boolean).join(' · '),
            a.template?.id,
            move('agents', a.id),
          ],
          '当前账户还没有 Agent',
        ),
      ];
    }
    const [a, tools] = await Promise.all([
      activeRead('agents/' + eid(id)),
      activeRead('agents/' + eid(id) + '/tools'),
    ]);
    const configure = initial => configureAgent(id, {
      initial, signal:reader.signal, onSaved:confirmation => open('agents', id, {replace:true, confirmation}),
    });
    return [
      controls(
        client.canChat(id) && button('与 Agent 对话', () => client.chat(id), 'desk-button primary'),
        button('编辑 Agent', () => configure('profile')),
        button('工作区与服务', () => configure('workspaces')),
        button('绑定工具', () => configure('tools')),
        identity.admin && button('高级授权', () => {
          edit('高级授权 · ' + (a.name || id), [field('grants', '授权范围', a.grants || {}, 'json')], async v => {
            const saved = await call('agents/' + eid(id), 'PATCH', {...rev(a), grants:v.grants});
            await client.reloadAgents(saved);
            await open('agents', id, {replace:true});
          });
        }),
        discuss({action:'update_agent',agent_id:id}, '我想调整 Agent ' + id + ' 的'),
      ),
      facts([
        ['名称', a.name],
        ['标识', id],
        ['描述', a.description || '—'],
        ['模型', typeof a.model === 'string' ? a.model : a.model?.default || '宿主默认'],
        ['模板', a.template?.id],
        ['所有者', a.owner],
        ['当前修订', a.revision],
        ['自我管理', a.self_management?.enabled ? '可调整获准字段' : '只读'],
      ]),
      data('系统提示词', {
        所有者指令: (a.instructions ? a.instructions.owner : a.system_prompt) ?? '使用宿主默认提示词',
        Agent自写指令: a.instructions?.self || '已留空',
      }),
      data('工具绑定与授权', { tools: a.tools, grants: a.grants }),
      group('实际可用工具', agentToolRows(tools, id)),
      data('Agent spec', a),
    ];
  }
  function installVersion(defaultId = '') {
    edit(
      '安装插件版本',
      [
        ident('id', '包标识', defaultId),
        ident('version', '版本', '1.0.0'),
        field('manifest', '包清单', {}, 'json'),
        field('code', 'plugin.lua', '', 'code', { required: true }),
        field('templates', '模板', [], 'json'),
      ],
      async (v) => {
        const { id, ...bundle } = v;
        await call('plugins/' + eid(id) + '/versions', 'POST', bundle);
        if (current?.section === 'plugins') await open('plugins', current.id, { replace: true });
      },
      '安装',
    );
  }
  function instanceForm(p, pkg) {
    const fields = [
      ...(!p ? [ident()] : []),
      ident('package', '包标识', p?.package || pkg?.id || ''),
      ident('version', '启用版本', p?.version || pkg?.version || '1.0.0'),
      field('enabled', '启用实例', p?.enabled || false, 'checkbox'),
      field('allowed_owners', '可访问的所有者（留空沿用默认范围）', p?.allowed_owners?.join(', ') || ''),
    ];
    edit(p ? '编辑插件实例' : '创建插件实例', fields, async (v) => {
      const payload = { ...v, ...(p ? rev(p) : {}) };
      if (v.allowed_owners.trim() || p?.allowed_owners)
        payload.allowed_owners = v.allowed_owners
          .split(',')
          .map((x) => x.trim())
          .filter(Boolean);
      else delete payload.allowed_owners;
      const saved = await call(p ? 'plugins/' + eid(p.id) : 'plugins', p ? 'PATCH' : 'POST', payload);
      await open('plugins', saved.id, { replace: true });
    });
  }
  function externalAction(title, run) {
    const output = node('div', 'desk-result');
    const b = button(title, async () => {
      const value = await run();
      output.replaceChildren(data(title, value, true));
    });
    return group('', controls(b), output);
  }
  function discuss(target, question) {
    // Ask the host about this operation, not just the presence of an Action in
    // the catalog. Scope, delegated authority and default selections can change.
    return button('与 Agent 讨论', () => {
      const actor = identity;
      const box = node('div', 'as-discussion');
      const topic = node('select');
      const agents = node('select');
      const status = node('small');
      status.setAttribute('role', 'status');
      const add = (control, title) => {
        const label = node('label', 'as-field');
        label.append(node('span', '', title), control);
        control.setAttribute('aria-label', title);
        box.append(label);
      };
      if (target.action === 'update_agent') {
        for (const [id, name] of [['name','名称'], ['description','描述'], ['instructions.self','自写指令'],
          ['tools','工具绑定'], ['default_services','默认 Service'], ['default_workspaces','默认工作区'],
          ['model','模型'], ['avatar','头像'], ['extensions','Agent 级插件配置'],
          ['inference','推理参数']]) topic.add(new Option(name, id));
        add(topic, '想调整的内容');
      }
      add(agents, '选择 Agent');
      box.append(status);
      const query = () => new URLSearchParams(topic.value ? {...target,field:topic.value} : target);
      const candidates = async () => {
        const rows = await activeRead('management-candidates?' + query());
        return rows.filter(a => client.canChat(a.id));
      };
      let version = 0;
      const load = async () => {
        const request = ++version;
        agents.replaceChildren();
        agents.disabled = true;
        send.disabled = true;
        status.textContent = '正在检查可用权限…';
        try {
          const rows = await candidates();
          if (request !== version || actor !== identity || !box.isConnected) return;
          for (const row of rows) agents.add(new Option(row.name ? row.name + ' · ' + row.id : row.id, row.id));
          status.textContent = rows.length ? '下一步只填写对话草稿，确认发送后才会执行。' :
            '没有具备相应权限的 Agent。请检查自我管理范围或已选的管理服务。';
          agents.disabled = send.disabled = !rows.length;
        } catch (e) {
          if (version === request) status.textContent = e.message;
        }
      };
      const send = edit('与 Agent 讨论', [field('agent','讨论对象',{element:box,read:() => agents.value},'custom')], async ({agent}) => {
        const request = ++version;
        const rows = await candidates();
        if (version !== request || actor !== identity || !editor.open || !box.isConnected) return false;
        if (!rows.some(a => a.id === agent)) {
          await load();
          throw Error('权限已变化，请重新选择。');
        }
        const text = topic.value ? question + topic.selectedOptions[0].text + '。请先和我确认具体改动。' : question;
        await client.draftWithAgent(agent, text);
      }, '填写草稿', () => !agents.disabled && !!agents.value);
      topic.addEventListener('change', load);
      load();
    }, 'desk-link');
  }

  let scanInProgress;
  async function scanLocalOi(actor) {
    if (!actor?.admin || actor !== identity) return [];
    if (scanInProgress?.actor === actor) return scanInProgress.result;
    const result = requestFor(actor, 'oi/local', 'GET').then(({candidates}) => {
      if (actor !== identity) return [];
      const offer = byId('oi-local-offer');
      offer.replaceChildren();
      const available = candidates.filter(c => !c.connected);
      offer.hidden = !available.length;
      if (available.length) offer.append(node('strong', 'section-label', '发现本机 Loom OI'));
      for (const candidate of available) {
        const status = node('small', 'oi-scan-status', candidate.url);
        const start = button('一键连接', async () => {
          try { await connectOi(actor, candidate.url, false, () => status.isConnected); }
          catch (e) { if (actor === identity) status.textContent = e.message; }
        }, 'text-button');
        offer.append(status, start);
      }
      return candidates;
    });
    scanInProgress = {actor, result};
    try { return await result; }
    finally { if (scanInProgress?.result === result) scanInProgress = null; }
  }
  async function connectedOi(actor, id) {
    if (identity !== actor) return;
    dismiss();
    scanLocalOi(actor).catch(() => {});
    await open('plugins', id, {replace: true});
  }
  function showOiPairing(actor, url, pairing) {
    const verification = new URL(pairing.verification_url);
    if (verification.origin !== new URL(url).origin) throw Error('OIS 返回了不同地址的授权页面。');
    const form = byId('desk-form');
    const status = node('p', 'oi-notice', '等待 OIS 管理员确认。');
    status.setAttribute('role', 'status');
    const here = () => editor.open && status.isConnected && identity === actor;
    let checking = false;
    let stopped = false;
    const expires = Date.now() + Number(pairing.expires_in) * 1000;
    async function check() {
      if (checking || !here() || stopped) return;
      if (Date.now() >= expires) {
        status.textContent = '授权请求已过期。关闭后重新连接即可获取新验证码。';
        stopped = true;
        return;
      }
      checking = true;
      try {
        const result = await requestFor(actor, 'oi/pairings/' + eid(pairing.pairing_id) + '/complete', 'POST', {});
        if (!here()) return;
        if (result.status === 'connected') {
          stopped = true;
          await connectedOi(actor, result.instance);
        } else if (result.status === 'pending') status.textContent = '等待 OIS 管理员确认。';
        else throw Error('OIS 返回了无法识别的授权状态。');
      } catch (e) {
        if (here()) status.textContent = e.message;
        if (e.status === 404 || e.status === 410) stopped = true;
      }
      finally { checking = false; }
    }
    edit('授权 Loom OI', [], async () => { await check(); return false; }, '检查授权状态');
    const copy = node('div', 'oi-pairing');
    const link = node('a', 'desk-link', '打开 OIS 授权页');
    link.href = verification.href;
    link.target = '_blank';
    link.rel = 'noopener noreferrer';
    copy.append(node('p', '', '在 OIS 授权页输入验证码，分别确认工作区、设备管理和新应用的使用范围。远程安装需要设备管理授权，配对后还需为指定 Agent 勾选管理操作。'),
      node('code', 'oi-user-code', pairing.user_code), link);
    if (['127.0.0.1', '[::1]', 'localhost'].includes(verification.hostname) &&
        !['127.0.0.1', '[::1]', 'localhost'].includes(location.hostname)) {
      copy.append(node('small', '', '该地址指向 RA 所在机器。请在那台机器上打开 ' + verification.href));
    }
    form.querySelector('.desk-form-error').before(copy, status);
    async function poll() {
      if (!here() || stopped) return;
      await check();
      if (here() && !stopped) setTimeout(poll, 3500);
    }
    setTimeout(poll, 3500);
  }
  async function connectOi(actor, url, authorize, stillOpen) {
    const payload = authorize ? {url, authorize: true} : {url};
    const result = await requestFor(actor, 'oi/connect', 'POST', payload);
    if (identity !== actor || !stillOpen()) return;
    if (result.status === 'authorization_required') showOiPairing(actor, url, result);
    else if (result.status === 'connected') await connectedOi(actor, result.instance);
    else throw Error('无法识别 OIS 的连接状态。');
  }
  function oiSetup() {
    const actor = identity;
    if (!actor?.admin) return;
    const f = field('url', 'OIS 地址', '', 'url', {required: true, placeholder: 'https://oi.example.com'});
    edit('连接 Loom OI', [f], async ({url}) => {
      const input = byId('desk-form').elements.namedItem('url');
      await connectOi(actor, url.trim(), false, () => editor.open && input.isConnected);
    }, '连接');
  }
  async function oiSettings(instance = null, settings = {}) {
    const actor = identity;
    if (!actor?.admin) return;
    if (settings.transport === 'oi-http') {
      edit('工作区与工具设置', [
        field('auto_sync_services', '自动同步 Service 目录', settings.auto_sync_services !== false, 'checkbox'),
        field('workspace_management', '启用工作区管理', settings.workspace_management !== false, 'checkbox',
          {hint:'管理操作需要 OIS 单独授权。关闭管理不会停止远端实例。'}),
        field('auto_workspaces', '自动接入新发现的工作区', settings.auto_workspaces !== false, 'checkbox',
          {hint:'新项目会出现在选择器，已有会话的选择保持不变。'}),
        field('refresh_interval_secs', '刷新间隔（秒）', settings.refresh_interval_secs || 5, 'number'),
        field('workspace_aliases', '工作区的工具名前缀', settings.workspace_aliases || {}, 'json',
          {advanced:true, hint:'按 workspace_ref 映射稳定别名，用于解决同名项目冲突。'}),
        field('service_aliases', 'Service 的工具名前缀', settings.service_aliases || {}, 'json', {advanced:true}),
        field('workspaces', '手动登记的固定项目（可选）', settings.workspaces || [], 'json', {advanced:true}),
      ], async (values) => {
        await requestFor(actor, 'settings/' + eid(instance.id), 'PATCH', {...rev(settings), ...values,
          workspace_owner:settings.workspace_owner || actor.owner,
          refresh_interval_secs: Number(values.refresh_interval_secs)});
        await open('plugins', instance.id, {replace: true});
      });
      return;
    }
    const plugins = instance ? [] : await activeRead('plugins');
    let suggestion = 'office';
    for (let i = 2; plugins.some((p) => p.id === suggestion); i++) suggestion = 'office-' + i;
    const fields = [
      ...(!instance ? [ident('instance', '连接名称', suggestion)] : []),
      field('base_url', 'OIS 地址', settings.base_url || '', 'url', {
        required: true, placeholder: 'http://127.0.0.1:25220', hint: '填写 OIS 服务地址，例如 http://127.0.0.1:25220。',
      }),
      field('catalog_service', '目录 Service', settings.catalog_service || 'oi-catalog', 'text', { required: true }),
      field('catalog_credential_ref', '目录凭据引用', settings.catalog_credential_ref || '', 'text', {
        required: true, placeholder: 'oi-directory', hint: '使用宿主已配置的凭据名。例如 oi-directory 对应 LOOM_MCP_CREDENTIAL_OI_DIRECTORY。',
      }),
      field('consumer_credential_ref', '默认调用凭据', settings.consumer_credential_ref || '', 'text', {
        placeholder: 'oi-workbench', required: !!settings.consumer_credential_ref,
        hint: '用于读取工具和发起调用。各 Service 使用独立凭据时，可在下方分别指定。',
      }),
      field('service_credentials', 'Service 专用凭据', settings.service_credentials || {}, 'pairs'),
      field('workspaces', '已发布的项目工作区', settings.workspaces || [], 'json', {
        advanced: true, hint: '每项填写 workspace_ref、host（工具名前缀）、service 和 channel；需要映射已发布的成员名时填写 members。',
      }),
      field('service_aliases', '普通 Service 的工具名前缀', settings.service_aliases || {}, 'json', {
        advanced: true, hint: '默认使用 Service 名称。例如 {"workbench":"office_workbench"} 可区分同名服务。',
      }),
      field('refresh_interval_secs', '自动刷新间隔（秒）', settings.refresh_interval_secs || 30, 'number', { advanced: true }),
    ];
    let saved = instance;
    let savedSettings = settings;
    edit(instance ? '编辑旧版 OI 连接' : '连接旧版 OIS', fields, async (v) => {
      const origin = new URL(v.base_url.trim());
      if (!['https:', 'http:'].includes(origin.protocol) || origin.username || origin.password ||
          origin.search || origin.hash || origin.pathname !== '/') throw Error('请填写 OIS 的协议、主机和端口。');
      const id = instance?.id || v.instance.trim();
      if (!v.consumer_credential_ref.trim() && !Object.keys(v.service_credentials).length)
        throw Error('请设置默认调用凭据，或为要使用的 Service 添加专用凭据。');
      if (!Array.isArray(v.workspaces)) throw Error('项目工作区应填写 JSON 数组。');
      if (!v.service_aliases || typeof v.service_aliases !== 'object' || Array.isArray(v.service_aliases))
        throw Error('工具名前缀应填写以 Service 名称为键的 JSON 对象。');
      const interval = Number(v.refresh_interval_secs);
      if (!Number.isInteger(interval) || interval < 1 || interval > 86400) throw Error('刷新间隔应为 1 到 86400 秒的整数。');
      if (saved && saved.id !== id) throw Error('连接已创建为 ' + saved.id + '，请沿用这个名称继续配置。');
      if (!saved) saved = await requestFor(actor, 'plugins', 'POST', { id, package: 'internal-tools', version: '1.0.0', enabled: false });
      const change = {
        base_url: origin.origin, catalog_service: v.catalog_service.trim(), catalog_credential_ref: v.catalog_credential_ref.trim(),
        service_credentials: v.service_credentials, refresh_interval_secs: interval, ...rev(savedSettings),
      };
      if (v.consumer_credential_ref.trim()) change.consumer_credential_ref = v.consumer_credential_ref.trim();
      if (settings.workspaces || v.workspaces.length) change.workspaces = v.workspaces;
      if (settings.service_aliases || Object.keys(v.service_aliases).length) change.service_aliases = v.service_aliases;
      savedSettings = await requestFor(actor, 'settings/' + eid(id), 'PATCH', change);
      if (!saved.enabled) saved = await requestFor(actor, 'plugins/' + eid(id), 'PATCH', { ...rev(saved), enabled: true });
      if (identity !== actor) return;
      await open('plugins', id, { replace: true });
      const refresh = document.querySelector('#desk-content [data-oi-refresh]');
      if (refresh) refresh.click();
    }, '连接并发现服务');
  }

  async function grantOiService(service, agents, instance) {
    const actor = identity;
    if (!actor?.admin) return;
    if (!agents.length) {
      notice('请先创建一个 Agent，再绑定这个 Service。', true);
      return;
    }
    const active = client.currentAgent();
    const preferred = agents.find((a) => a.id === active)?.id || agents[0].id;
    edit('将 ' + service.service + ' 连接到 Agent', [
      field('agent_id', 'Agent', preferred, 'select', { required: true, options: agents.map((a) => [a.id, a.name ? a.name + ' · ' + a.id : a.id]) }),
      field('scope', '授予的工具集', service.id, 'text', { disabled: true, hint: 'Agent 可调用下列工具，也会获得这个 Service 此后发布的成员。' }),
      field('members', '当前工具', service.members.map((m) => m.slice(service.id.length + 1)).join('、'), 'textarea', { disabled: true }),
    ], async (v) => {
      const a = await requestFor(actor, 'agents/' + eid(v.agent_id));
      const tools = [...(a.tools || [])];
      const grants = { ...a.grants };
      if (!tools.some((b) => b?.toolset === service.id)) tools.push({ toolset: service.id });
      grants.toolsets = [...new Set([...(grants.toolsets || []), service.id])];
      await requestFor(actor, 'agents/' + eid(a.id), 'PATCH', { ...rev(a), tools, grants });
      if (identity !== actor) return;
      await client.reloadAgents();
      await open('plugins', instance.id, { replace: true });
    }, '授权并绑定');
  }

  function serviceWorkspace(instance, settings, discovery, agents) {
    const view = node('section', 'oi-workspace');
    const summary = node('div', 'oi-connection');
    const intro = node('div', 'oi-connection-copy');
    intro.append(node('h3', '', '服务目录'), node('p', '', settings.base_url || '配置 OIS 地址后，即可查看已发布的 Service。'));
    const refresh = button('刷新目录', async () => {
      refresh.textContent = '正在发现…';
      try {
        await call('plugins/' + eid(instance.id) + '/refresh', 'POST', {});
        if (view.isConnected) await open('plugins', instance.id, { replace: true, position: panel.scrollTop });
      } finally { refresh.textContent = '刷新目录'; }
    });
    refresh.dataset.oiRefresh = '';
    refresh.disabled = !instance.enabled || !settings.base_url;
    summary.append(intro, controls(
      button(settings.base_url ? '连接设置' : '配置连接', () => settings.base_url ? oiSettings(instance, settings) : oiSetup()),
      settings.transport === 'oi-http' && button('管理服务授权', () =>
        connectOi(identity, settings.base_url, true, () => view.isConnected)),
      refresh,
    ));
    view.append(summary);
    const services = discovery.services || [];
    const failureText = (message, reference) => {
      if (message.includes('missing MCP credential') && reference)
        return '宿主尚未提供凭据 ' + reference + '。请在 Harness 进程配置 LOOM_MCP_CREDENTIAL_' +
          reference.replaceAll('-', '_').toUpperCase() + ' 后刷新。';
      if (/status (401|403)/.test(message))
        return 'OI 拒绝了当前身份。请核对连接设置中的凭据引用以及 OIS 的 Service 授权。';
      if (message.includes('MCP transport:'))
        return '暂时无法连接 OIS。请检查服务地址和运行状态，再刷新目录。';
      return message;
    };
    if (!instance.enabled || discovery.stale || discovery.error || !services.length) {
      const reason = !instance.enabled ? '连接已停用。' : (discovery.error && failureText(discovery.error, settings.catalog_credential_ref)) ||
        (discovery.stale ? '连接设置已变化，等待重新发现。' : discovery.healthy ? '目录暂未发布任何 Service。' : '等待首次发现服务。');
      view.append(node('p', 'oi-notice', reason));
    }
    for (const item of discovery.conflicts || []) {
      view.append(node('p', 'oi-notice', item.agent_id + ' · ' + item.error));
    }
    const workspaceIssues = {
      SKILLS_UNAVAILABLE:'文件和终端可用，Skills 尚未就绪。安装并授权后会自动加入。',
      FILES_OR_TERMINAL_UNAVAILABLE:'请确认文件与终端工具已就绪，并指向同一项目目录。',
      AMBIGUOUS_WORKSPACE:'同一项目有多个来源，请在 OIC 中指定各工具所属的项目。',
      SERVICE_ID_CONFLICT:'工作区 Service 名已被占用，请在 OIS 中指定其他名称。',
    };
    for (const issue of discovery.workspace_issues || []) {
      view.append(node('p', 'oi-notice', issue.host + ' · ' + (workspaceIssues[issue.code] || issue.code)));
    }
    const cards = node('div', 'oi-services');
    for (const service of services) {
      const card = node('article', 'oi-service');
      card.dataset.service = service.id;
      const ready = instance.enabled && !discovery.stale && service.ready;
      const top = node('div', 'oi-service-head');
      const names = node('div', '');
      names.append(node('h4', '', service.service), node('small', '', service.id));
      top.append(names, node('span', 'oi-state ' + (ready ? 'ready' : ''), ready ? '可用' : '不可用'));
      card.append(top);
      if (service.error) card.append(node('p', 'oi-notice', failureText(service.error,
        settings.service_credentials?.[service.service] || settings.consumer_credential_ref)));
      const members = service.members || [];
      const items = node('div', 'oi-member-list');
      const memberLink = (member) => link(member.slice(service.id.length + 1), 'tools', member);
      items.append(...members.slice(0, 3).map(memberLink));
      if (members.length > 3) {
        const detail = node('details', 'oi-members');
        detail.append(node('summary', '', '另 ' + (members.length - 3) + ' 个工具'));
        const rest = node('div', 'oi-member-list');
        rest.append(...members.slice(3).map(memberLink));
        detail.append(rest); items.append(detail);
      } else if (!members.length) items.append(node('small', '', '暂无工具'));
      card.append(items);
      if (service.kind === 'manager' || service.kind === 'workspace' || service.workspaces?.length) {
        card.append(link(service.kind === 'manager' ? '管理这台主机的工作区' : '查看工作区', 'workspaces'));
        for (const project of service.workspaces || []) {
          card.append(node('p', 'oi-notice', client.projectLabel(project) +
            (settings.auto_workspaces ? ' · 新建会话时可选' : ' · 自动接入已关闭')));
        }
        cards.append(card);
        continue;
      }
      if (service.kind === 'host-manager') {
        card.append(node('p', 'oi-notice', '设备管理 · ' + (service.host || service.service) +
          '。在 Agent 设置里逐项授权，使用时仅在需要的会话中勾选。'));
        const target = node('select');
        target.setAttribute('aria-label', '设备管理授权对象');
        agents.forEach(a => target.add(new Option(a.name || a.id, a.id, false, a.id === client.currentAgent())));
        const configure = button('配置管理范围', () => configureAgent(target.value, {
          initial:'workspaces', signal:reader.signal,
          onSaved:() => open('plugins', instance.id, {replace:true}),
        }));
        configure.disabled = !agents.length;
        card.append(controls(target, configure));
        cards.append(card);
        continue;
      }
      if (service.kind === 'device-app') {
        card.append(node('p', 'oi-notice', '设备应用仅供获授权的 Agent 使用，请在「我的设备」管理。'));
        cards.append(card);
        continue;
      }
      if (service.kind && service.kind !== 'ordinary') {
        card.append(node('p', 'oi-notice', '此服务的用途声明无法识别，已暂停使用。'));
        cards.append(card);
        continue;
      }
      const bound = agents.filter((a) => (a.tools || []).some((b) => b?.toolset === service.id) && a.grants?.toolsets?.includes(service.id));
      const actions = controls();
      const available = agents.filter((a) => !bound.includes(a));
      if (available.length || !bound.length) {
        const assign = button('连接到 Agent', () => grantOiService(service, available, instance));
        assign.disabled = !ready || !members.length || !available.length;
        actions.append(assign);
      }
      const prompt = members.includes(service.id + '.list_skills') ? '请使用 list_skills 列出这个主机上的 Skill，并说明各自的用途。'
        : members.includes(service.id + '.list_hosts') ? '请使用 list_hosts 查看已连接的主机和在线状态。'
          : '请介绍 ' + service.service + ' 工具集中你可以使用哪些工具。';
      bound.filter((a) => client.canChat(a.id)).forEach((a) => {
        const chat = button('与' + (a.name || a.id) + '对话', () => client.draftWithAgent
          ? client.draftWithAgent(a.id, prompt) : client.chat(a.id), 'desk-link');
        chat.dataset.chatAgent = a.id;
        chat.title = a.id;
        chat.disabled = !ready;
        actions.append(chat);
      });
      card.append(actions);
      cards.append(card);
    }
    if (cards.childElementCount) view.append(cards);
    return view;
  }
  async function oiView() {
    if (!identity.admin) throw Error('请使用管理员账户配置 OI 连接。');
    const items = (await activeRead('plugins')).filter((p) => p.package === 'internal-tools');
    const actor = identity;
    const scan = button('查找本机 Loom OI', async () => {
      const found = await scanLocalOi(actor);
      if (!scan.isConnected || identity !== actor) return;
      scanResult.replaceChildren();
      const candidates = found.filter(c => !c.connected);
      if (candidates.length) {
        for (const c of candidates) scanResult.append(node('small', '', c.url),
          button('一键连接', () => connectOi(actor, c.url, false, () => scanResult.isConnected)));
      } else scanResult.textContent = found.length ? '本机发现的 OIS 已连接。' : '未发现本机 OIS，可手动填写地址。';
    });
    const scanResult = node('div', 'desk-controls');
    scanResult.setAttribute('role', 'status');
    const legacy = node('details', 'oi-advanced');
    legacy.append(node('summary', '', '兼容旧版 OIS'), button('使用旧版目录连接', () => oiSettings()));
    const connectionControls = controls(button('连接 Loom OI', oiSetup, 'desk-button primary'), scan,
      link('发现应用', 'discover'), link('我的设备', 'devices'));
    if (items.length === 1) {
      const instance = items[0];
      const [settings, discovery, agents] = await Promise.all([
        activeRead('settings/' + eid(instance.id)), activeRead('plugins/' + eid(instance.id) + '/discovery'), activeRead('agents'),
      ]);
      return [
        connectionControls, scanResult, link(instance.id + ' · 实例详情', 'plugins', instance.id),
        serviceWorkspace(instance, settings, discovery, agents),
        legacy,
      ];
    }
    return [
      connectionControls, scanResult,
      list(items, (p) => [p.id, 'Loom OI', p.enabled ? '已启用' : '已停用', move('plugins', p.id)], '还没有 OI 连接。'),
      legacy,
    ];
  }

  function pluginSettings(id, settings, schema) {
    const config = { ...settings };
    delete config.revision;
    const properties = Object.entries(schema?.properties || {});
    const titles = {
      base_url: 'OIS 地址',
      catalog_service: '目录 Service',
      catalog_credential_ref: '目录凭据引用',
      consumer_credential_ref: '业务消费凭据引用',
      service_credentials: '按 Service 指定凭据引用',
      refresh_interval_secs: '刷新间隔（秒）',
      principals: '各身份的采样设置',
    };
    const fs = properties.map(([key, s]) => {
      const options = { required: schema.required?.includes(key), hint: s.description };
      if (s.enum)
        return field(key, titles[key] || key, config[key] ?? s.default ?? s.enum[0], 'select', {
          ...options,
          options: s.enum,
        });
      if (s.type === 'object' || s.type === 'array')
        return field(
          key,
          titles[key] || key,
          config[key] ?? s.default ?? (s.type === 'array' ? [] : {}),
          'json',
          options,
        );
      if (s.type === 'boolean')
        return field(key, titles[key] || key, config[key] ?? s.default ?? false, 'checkbox', options);
      return field(
        key,
        titles[key] || key,
        config[key] ?? s.default ?? '',
        s.type === 'number' || s.type === 'integer' ? 'number' : 'text',
        options,
      );
    });
    if (!fs.length) fs.push(field('settings', '实例设置', config, 'json'));
    edit('编辑插件设置', fs, async (v) => {
      const changed = properties.length ? { ...config } : v.settings;
      for (const [k, s] of properties) {
        if (v[k] === '' && !(k in config)) continue;
        changed[k] = s.type === 'integer' || s.type === 'number' ? Number(v[k]) : v[k];
      }
      await call('settings/' + eid(id), 'PATCH', { ...changed, ...rev(settings) });
      await open('plugins', id, { replace: true });
    });
  }
  async function pluginsView(id) {
    if (!id) {
      const [rows, packages] = await Promise.all([activeRead('plugins'), activeRead('catalog/packages')]);
      return [
        controls(
          button('连接 Loom OI', () => oiSetup(), 'desk-button primary'),
          button('创建实例', () => instanceForm(null)),
          button('安装插件版本', () => installVersion()),
          discuss({action:'install_plugin'}, '我想为当前工作台添加插件。请先了解我的需求，再对照已经安装的能力给出方案。'),
        ),
        group(
          '实例',
          list(rows, (p) => [
            p.id,
            p.package + ' · ' + p.version,
            p.enabled ? '已启用' : '已停用',
            move('plugins', p.id),
          ]),
        ),
        group(
          '从已安装包创建实例',
          list(packages, (p) => [
            p.id,
            p.description || p.id,
            (p.official ? '官方 · ' : '') + p.version,
            () => instanceForm(null, p),
          ]),
        ),
      ];
    }
    const p = await activeRead('plugins/' + eid(id));
    const [settings, versions, schema] = await Promise.all([
      activeRead('settings/' + eid(id)),
      activeRead('plugins/' + eid(p.package) + '/versions'),
      activeRead('settings/' + eid(id) + '/schema'),
    ]);
    const installed = versions.find((v) => v.version === p.version) || {};
    const sections = [
      controls(
        button('编辑实例', () => instanceForm(p)),
        p.package !== 'internal-tools' && button('编辑设置', () => pluginSettings(id, settings, schema)),
        button('安装版本', () => installVersion(p.package)),
        p.package !== 'internal-tools' && discuss({action:'get_plugin',instance_id:id}, '请帮我检查插件实例 ' + id + '，了解它有哪些可调整的设置。'),
      ),
      facts([
        ['状态', p.enabled ? '已启用' : '已停用'],
        ['包', p.package],
        ['生效版本', p.version],
        ['说明', installed.manifest?.description],
      ]),
      data('配置与设置约束', { settings, schema }),
      group(
        '已安装的版本',
        list(versions, (v) => [
          v.version,
          v.manifest?.description || p.package,
          v.version === p.version ? '当前版本' : '',
        ]),
      ),
      data('插件贡献', {
        tools: installed.tools,
        toolsets: installed.toolsets,
        templates: installed.templates,
        routes: installed.routes,
        manifest: installed.manifest,
      }),
    ];
    if (p.package === 'internal-tools') {
      const [discovery, agents] = await Promise.all([activeRead('plugins/' + eid(id) + '/discovery'), activeRead('agents')]);
      const more = node('details', 'oi-advanced');
      more.append(node('summary', '', '实例与技术详情'), ...sections, data('目录诊断原文', discovery));
      return [serviceWorkspace(p, settings, discovery, agents),
        controls(discuss({action:'get_plugin',instance_id:id}, '我正在使用 OI 连接 ' + id + '。请帮我检查它能访问的 Host 和 Service，先说明当前配置。')),
        more];
    }
    return sections;
  }
  function toolForm(t) {
    edit(
      t ? '编辑独立工具' : '创建独立工具',
      [
        ...(!t ? [ident()] : []),
        field('description', '说明', t?.description || ''),
        field('input_schema', '输入 Schema', t?.input_schema || { type: 'object', properties: {} }, 'json'),
        field('exposure', '调用方式', t?.direct ? 'direct' : t?.exposure || 'code', 'select', {
          options: [
            ['code', '代码调用'],
            ['direct', '直接调用'],
          ],
        }),
        field('requires_approval', '调用前需要审批', t?.requires_approval || false, 'checkbox'),
        field('allowed_agents', '允许的 Agent ID（逗号分隔）', t?.allowed_agents?.join(', ') || ''),
        field('code', 'Lua 处理器', t?.code || '', 'code', {
          required: !t,
          hint: t ? '留空保留原实现。' : '',
        }),
        field('suggestion_label', '对话建议标题', t?.webui?.suggestion?.label || '', 'text', { advanced: '输入框建议', maxLength: 64 }),
        field('suggestion_prompt', '草稿内容', t?.webui?.suggestion?.prompt || '', 'textarea', {
          advanced: '输入框建议', maxLength: 1200, hint: '用户点选建议时，将这段文字填入 Agent 的输入框。',
        }),
      ],
      async (v) => {
        const label = v.suggestion_label.trim(), prompt = v.suggestion_prompt.trim();
        if (Boolean(label) !== Boolean(prompt)) throw Error('请同时填写建议标题和草稿内容，或将两项都留空。');
        delete v.suggestion_label;
        delete v.suggestion_prompt;
        if (label || t?.webui?.suggestion) {
          v.webui = { ...t?.webui };
          if (label) v.webui.suggestion = { label, prompt };
          else delete v.webui.suggestion;
        }
        v.allowed_agents = v.allowed_agents
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean);
        if (t && !v.code) delete v.code;
        const saved = await call(t ? 'catalog/tools/' + eid(t.id) : 'catalog/tools', t ? 'PATCH' : 'POST', {
          ...v,
          ...(t ? rev(t) : {}),
        });
        await open('tools', saved.id, { replace: true });
      },
    );
  }
  async function toolsView(id) {
    if (!identity.admin) {
      const a = client.currentAgent();
      return a
        ? [group('当前 Agent 的实际工具', agentToolRows(await activeRead('agents/' + eid(a) + '/tools'), a))]
        : [node('p', 'desk-empty', '请先选择 Agent。')];
    }
    const rows = await activeRead('catalog/tools');
    if (!id)
      return [
        packagesMenu(),
        controls(button('创建独立工具', () => toolForm(null), 'desk-button primary')),
        list(rows, (t) => [t.id, t.description, t.source, move('tools', t.id)], '目录中还没有已登记的工具'),
      ];
    const t = rows.find((t) => t.id === id);
    if (!t)
      return [packagesMenu(), node('p', 'desk-empty', '此工具由宿主内置，可从 Agent 的实际工具目录查看。')];
    return [
      packagesMenu(),
      controls((t.source === 'home' || id.startsWith('home.')) && button('编辑工具', () => toolForm(t))),
      facts([
        ['标识', id],
        ['说明', t.description],
        ['来源', t.source],
        ['实例', t.instance],
        ['版本', t.revision],
      ]),
      data('输入定义', t.input_schema, true),
      data('执行配置', t),
      t.revision &&
        externalAction('读取已保存的修订', () =>
          activeRead('catalog/tools/' + eid(id) + '/versions/' + eid(t.revision)),
        ),
    ];
  }
  async function setForm(s) {
    const tools = await activeRead('catalog/tools');
    const members = s?.members || [];
    edit(
      s ? '编辑工具集' : '创建工具集',
      [
        ...(!s ? [ident()] : []),
        field('members', '成员', members, 'multiple', {
          options: Array.from(new Set([...members, ...tools.map((t) => t.id)])),
        }),
        field('more', '其他成员标识（逗号分隔）', ''),
      ],
      async (v) => {
        v.members = Array.from(
          new Set([
            ...v.members,
            ...v.more
              .split(',')
              .map((x) => x.trim())
              .filter(Boolean),
          ]),
        );
        delete v.more;
        const saved = await call(
          s ? 'catalog/toolsets/' + eid(s.id) : 'catalog/toolsets',
          s ? 'PATCH' : 'POST',
          { ...v, ...(s ? rev(s) : {}) },
        );
        await open('sets', saved.id, { replace: true });
      },
    );
  }
  function routeForm(route) {
    edit(
      route ? '编辑模型路由' : '创建模型路由',
      [
        ...(!route ? [field('id', '路由标识', '', 'text', {
          required: true,
          placeholder: 'chat 或 free',
          hint: '仅小写字母、数字、短横线和下划线。',
        })] : []),
        field('base_url', 'Chat Completions 地址', route?.base_url || '', 'url', {
          required: true,
          placeholder: 'http://127.0.0.1:3430/v1',
          hint: '可自动补全 /chat/completions；带凭据的非回环地址必须使用 HTTPS。',
        }),
        field('model', '提供方模型或别名', route?.model || '', 'text', { required: true }),
        field('api_key_env', '凭据环境变量', route?.api_key_env || '', 'text', {
          placeholder: 'MAGPIE_LANE_CHAT_KEY',
          hint: '与直接保存凭据二选一。',
        }),
        field('api_key', '直接保存凭据', '', 'password', {
          placeholder: route?.api_key_set ? '已保存（留空保持不变）' : '输入后只写不读',
          hint: '不会被回显；输入空值则保持不变。',
        }),
        field('images', '支持图片输入', route?.images || false, 'checkbox'),
        field('replay_reasoning', '工具轮次回传推理内容', route?.replay_reasoning || false, 'checkbox'),
      ],
      async (v) => {
        if (!v.api_key) delete v.api_key;
        const saved = await call(
          route ? 'model-routes/' + eid(route.id) : 'model-routes',
          route ? 'PATCH' : 'POST',
          v,
        );
        await open('routes', saved.id, { replace: true });
      },
      '保存路由',
      () => identity?.admin,
    );
  }
  async function routesView(id) {
    if (!identity.admin) throw Error('模型路由仅管理员可配置');
    const rows = await activeRead('model-routes');
    if (!id) {
      return [
        controls(button('创建模型路由', () => routeForm(null), 'desk-button primary')),
        list(rows, (r) => [
          r.id,
          r.model,
          r.api_key_env || (r.api_key_set ? '已保存凭据' : '无凭据'),
          move('routes', r.id),
        ], '还没有运行时模型路由'),
      ];
    }
    const route = rows.find((r) => r.id === id);
    if (!route) throw Error('找不到模型路由');
    return [
      controls(
        button('编辑路由', () => routeForm(route), 'desk-button primary'),
        button('移除路由', async () => {
          if (!window.confirm('移除模型路由 ' + id + '？')) return;
          await call('model-routes/' + eid(id), 'DELETE');
          await open('routes', undefined, { replace: true });
        }),
      ),
      facts([
        ['标识', id],
        ['地址', route.base_url],
        ['模型', route.model],
        ['图片', route.images ? '支持' : '不支持'],
        ['推理回传', route.replay_reasoning ? '启用' : '关闭'],
        ['凭据', route.api_key_env ? '环境变量引用' : route.api_key_set ? '已保存凭据' : '无'],
      ]),
      data('路由记录', route, true),
    ];
  }
  async function setsView(id) {
    const rows = await activeRead('catalog/toolsets');
    if (!id)
      return [
        packagesMenu(),
        controls(button('创建工具集', () => setForm(null), 'desk-button primary')),
        list(rows, (s) => [s.id, String((s.members || []).length) + ' 个工具', s.source, move('sets', s.id)]),
      ];
    const s = rows.find((x) => x.id === id);
    if (!s) throw Error('找不到该工具集');
    return [
      packagesMenu(),
      s.editable && controls(button('编辑成员', () => setForm(s))),
      facts([
        ['来源', s.source],
        ['状态', s.status],
        ['说明', s.reason],
      ]),
      group(
        '成员',
        list(s.members || [], (m) => [m, '', '', move('tools', m)]),
      ),
      data('工具集记录', s),
    ];
  }
  function connectionForm(c) {
    edit(
      c ? '编辑 MCP 连接' : '新建 MCP 连接',
      [
        ...(!c ? [ident(), ident('instance', '插件实例')] : []),
        ident('url', 'MCP 端点', c?.url || ''),
        field('credential_ref', '凭据引用', c?.credential_ref || ''),
        field('receipt_source', '回执来源', c?.receipt_source || ''),
      ],
      async (v) => {
        const target = c ? 'mcp/connections/' + eid(c.instance) + '/' + eid(c.id) : 'mcp/connections';
        const saved = await call(target, c ? 'PATCH' : 'POST', { ...v, ...(c ? rev(c) : {}) });
        await open('connections', JSON.stringify([saved.instance, saved.id]), { replace: true });
      },
    );
  }
  async function connectionsView(id) {
    if (!id)
      return [
        packagesMenu(),
        controls(button('新建连接', () => connectionForm(null), 'desk-button primary'), link('OI 连接', 'oi')),
        list(await activeRead('mcp/connections'), (c) => [
          c.id,
          c.url,
          c.instance,
          move('connections', JSON.stringify([c.instance, c.id])),
        ]),
      ];
    const [instance, key] = JSON.parse(id),
      path = 'mcp/connections/' + eid(instance) + '/' + eid(key);
    const c = await activeRead(path);
    return [
      packagesMenu(),
      facts([
        ['连接', key],
        ['实例', instance],
        ['地址', c.url],
        ['凭据引用', c.credential_ref],
      ]),
      controls(button('编辑连接', () => connectionForm(c))),
      externalAction('刷新工具发现', () => call(path + '/refresh', 'POST', {})),
      externalAction('上次发现结果', () => activeRead(path + '/discovery')),
    ];
  }

  function runRows(rows, usage) {
    const summaries=new Map(usage?.runs.map(r => [r.run_id,window.LoomUsage.runLabel(r)]));
    return list(rows.slice().reverse(), (r) => [
      r.id,
      [r.agent_id, time(r.created_at), summaries.get(r.id)].filter(Boolean).join(' · '),
      stateTitle(r.status),
      move('runs', r.id),
    ]);
  }

  const sessionName = (s) => s.title || s.first_user_preview || '会话 ' + s.id.slice(-6);
  function openSessionFromConsole(s) {
    return client.listAgents().some((a) => a.id === s.agent_id && a.owner === identity.owner)
      ? client.chat(s.agent_id, s.id) : open('session', s.id);
  }
  async function sessionsView() {
    const sessions = await activeRead('sessions?include=preview');
    return [list(sessions.slice().reverse(), (s) => [
      sessionName(s), [s.agent_id, time(s.created_at)].filter(Boolean).join(' · '), '',
      () => openSessionFromConsole(s),
    ], '暂无会话')];
  }

  function overviewMetric(title, count, section, hint) {
    const tile = button('', move(section), 'overview-metric');
    const arrow = node('span', 'overview-arrow');
    arrow.setAttribute('aria-hidden', 'true');
    tile.append(node('span', 'overview-metric-label', title), arrow,
      node('strong', 'overview-value', count ?? '—'));
    if (hint) tile.append(node('small', 'overview-hint', hint));
    return tile;
  }

  function overviewPanel(id, title, section, allLabel) {
    const box = node('section', 'overview-panel');
    box.id = id;
    const head = node('div', 'overview-panel-head');
    const heading = node('h3', '', title);
    heading.id = id + '-heading';
    box.setAttribute('aria-labelledby', heading.id);
    const all = button('查看全部', move(section), 'overview-link');
    all.setAttribute('aria-label', allLabel);
    head.append(heading, all);
    box.append(head);
    return box;
  }

  function overviewAgents(agents) {
    const panel = overviewPanel('overview-agents', 'Agent', 'agents', '查看全部 Agent');
    const rows = node('div', 'overview-agent-list');
    for (const a of agents.slice(0, 4)) {
      const row = node('div', 'overview-agent');
      const name = a.name || a.id;
      const resource = button('', move('agents', a.id), 'overview-agent-resource');
      resource.setAttribute('aria-label', '查看 Agent 配置 · ' + name);
      const mark = client.agentAvatar(a);
      const copy = node('span', 'overview-row-name');
      const model = typeof a.model === 'string' ? a.model : a.model?.default;
      const detail = a.owner !== identity.owner ? a.owner : model;
      copy.append(node('strong', '', name), node('small', '', detail || a.id));
      resource.append(mark, copy);
      row.append(resource);
      if (a.owner === identity.owner) {
        const chat = button('对话', () => client.chat(a.id), 'overview-chat');
        chat.setAttribute('aria-label', '与 ' + name + ' 对话');
        row.append(chat);
      }
      rows.append(row);
    }
    if (!agents.length) rows.append(node('p', 'overview-empty', '当前账户还没有 Agent'));
    panel.append(rows);
    const actions = node('div', 'overview-agent-actions');
    if (permitted('agents', 'post')) {
      actions.append(button('创建 Agent', createAgent, 'desk-button'));
    }
    actions.append(discuss({action:'list_agents'}, '请先和我确认要管理哪些 Agent 和工具，再检查当前的配置与权限。'));
    panel.append(actions);
    return panel;
  }

  async function overviewView(_, refreshing) {
    const [activityRead, agentsRead] = await Promise.allSettled([
      activeRead('console/overview'),
      refreshing ? client.reloadAgents() : Promise.resolve(),
    ]);
    if (activityRead.status === 'rejected' && activityRead.reason.name === 'AbortError') {
      throw activityRead.reason;
    }
    const agents = client.listAgents();
    const names = new Map(agents.map((a) => [a.id, a.name || a.id]));
    const snapshot = activityRead.status === 'fulfilled' ? activityRead.value : null;

    const counts = snapshot?.run_counts;
    const total = counts && Object.values(counts).reduce((a, b) => a + b, 0);
    const activeStates = Object.entries(counts || {})
      .filter(([status]) => !['completed', 'cancelled', 'failed'].includes(status))
      .map(([status, count]) => count + ' ' + stateTitle(status))
      .join(' · ');
    const metrics = node('div', 'overview-metrics');
    metrics.append(
      overviewMetric('可见 Agent', agents.length, 'agents'),
      overviewMetric('累计运行', total, 'runs', activeStates),
      overviewMetric('会话总数', snapshot?.session_count, 'sessions'),
    );

    const agentPanel = overviewAgents(agents);
    if (agentsRead.status === 'rejected') {
      const warning = node('p', 'overview-error', 'Agent 列表刷新失败，显示上次读取的结果。');
      warning.setAttribute('role', 'status');
      agentPanel.append(warning);
    }

    if (!snapshot) {
      const error = node('div', 'overview-error');
      error.setAttribute('role', 'status');
      const reason = activityRead.reason?.message;
      error.append(node('span', '', '运行与会话读取失败' + (reason ? ' · ' + reason : '')),
        button('重试', editThen('overview'), 'desk-button'));
      return [metrics, error, agentPanel];
    }

    const runPanel = overviewPanel('overview-runs', '最近运行', 'runs', '查看全部运行');
    const sessionPanel = overviewPanel('overview-sessions', '最近会话', 'sessions', '查看全部会话');
    const clock = new Intl.DateTimeFormat('zh-CN', {
      month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false,
    });
    function timestamp(value) {
      const date = node('time', 'overview-time');
      if (!value) return date;
      const parsed = new Date(typeof value === 'number' && value < 1e12 ? value * 1000 : value);
      if (Number.isFinite(parsed.getTime())) {
        date.dateTime = parsed.toISOString();
        date.textContent = clock.format(parsed);
        date.title = time(value);
      }
      return date;
    }
    const sessionTitles = new Map(snapshot.recent_sessions.map((s) => [s.id, s.title || s.first_user_preview]));
    for (const run of snapshot.recent_runs) {
      const row = button('', move('runs', run.id), 'overview-row overview-run');
      row.dataset.runId = run.id;
      const session = sessionTitles.get(run.session_id);
      const context = session || (run.session_id && '…' + run.session_id.slice(-8));
      row.title = ['运行 ' + run.id, context && '所属会话 · ' + (session || run.session_id)].filter(Boolean).join('\n');
      const key = node('span', 'overview-row-name');
      const name = node('span', 'overview-run-name');
      name.append(node('strong', '', names.get(run.agent_id) || run.agent_id || '运行'),
        node('small', 'overview-id', '#' + run.id.slice(-6)));
      key.append(name, node('small', '', context ? '会话 · ' + context : run.id));
      const state = node('span', 'overview-state', stateTitle(run.status));
      state.dataset.status = run.status;
      row.append(key, state, timestamp(run.created_at));
      runPanel.append(row);
    }
    if (!snapshot.recent_runs.length) runPanel.append(node('p', 'overview-empty', '暂无运行记录'));

    for (const s of snapshot.recent_sessions) {
      const row = button('', () => openSessionFromConsole(s), 'overview-row overview-session');
      row.dataset.sessionId = s.id;
      const key = node('span', 'overview-row-name');
      key.append(node('strong', '', sessionName(s)), node('small', '', names.get(s.agent_id) || s.agent_id));
      row.append(key, timestamp(s.created_at));
      sessionPanel.append(row);
    }
    if (!snapshot.recent_sessions.length) sessionPanel.append(node('p', 'overview-empty', '暂无会话'));
    const activity = node('div', 'overview-activity');
    activity.append(runPanel, sessionPanel);
    return [metrics, agentPanel, activity];
  }
  function supplement(r, cancel = false) {
    const op = client.uid();
    edit(
      cancel ? '取消运行' : '补充输入',
      [
        field('text', cancel ? '取消说明' : '消息', cancel ? '请求取消本次运行。' : '', 'textarea', {
          required: true,
        }),
      ],
      async (v) => {
        if (cancel) {
          await call('sessions/' + eid(r.session_id) + '/control', 'POST',
            {action: 'stop', run_id: r.id, reason: v.text}, 'control-' + op);
        } else {
          const ev = await call('events', 'POST', {content: v.text}, 'event-' + op);
          await call('events/' + eid(ev.id) + '/deliveries', 'POST',
            {target: {session_id: r.session_id}, run_id: r.id, action: 'add_input'}, 'delivery-' + op);
        }
        await open('runs', r.id, { replace: true });
      },
      cancel ? '确认取消' : '发送',
    );
  }
  async function runsView(id) {
    if (!id) return [runRows(await activeRead('runs'))];
    const path = 'runs/' + eid(id);
    const [r, calls, models, steps, usage] = await Promise.all([
      activeRead(path),
      activeRead(path + '/tool-calls'),
      activeRead(path + '/model-calls'),
      activeRead(path + '/steps'),
      activeRead(path + '/usage').catch(()=>null),
    ]);
    const finished = ['completed', 'cancelled', 'failed'].includes(r.status);
    return [
      window.LoomUsage.runDetails(usage,id),
      facts([
        ['状态', stateTitle(r.status)],
        ['Agent', r.agent_id],
        ['受理时间', time(r.created_at)],
        ['目标', r.goal?.objective],
        ['等待', r.waiting_for],
        ['唤醒原因', r.wake_reason],
        ['停止原因', r.stop_reason || r.error],
      ]),
      controls(
        link('会话详情', 'session', r.session_id),
        link('Agent 详情', 'agents', r.agent_id),
        !finished && button('补充输入', () => supplement(r)),
        !finished && button('取消运行', () => supplement(r, true)),
        r.reply_id && link('交付的回复', 'reply', r.reply_id),
      ),
      group(
        '模型调用',
        list(
          models,
          (m) => [m.model || m.id, m.id, stateTitle(m.status), move('modelcall', m.id)],
          '暂无模型调用',
        ),
      ),
      group(
        '工具调用',
        list(
          calls,
          (c) => [window.LoomWorkspaces.toolLabel(c), c.id, stateTitle(c.status), move('toolcall', c.id)],
          '暂无工具调用',
        ),
      ),
      r.system_prompt_event_id && controls(link('基础系统指令事件', 'events', r.system_prompt_event_id)),
      data('执行时间线', steps),
      data('运行记录', r),
    ];
  }
  async function modelView(id) {
    const m = await activeRead('model-calls/' + eid(id)),
      t = m.timing || {},
      usage = m.usage || {};
    const latency = (v) =>
      v && t.request_started_us ? ((v - t.request_started_us) / 1000).toFixed(1) + ' ms' : null;
    const messages = m.messages || [];
    const hasImage = messages.some(
      (message) =>
        Array.isArray(message.content) && message.content.some((part) => part.type === 'image_url'),
    );
    return [
      facts([
        ['模型', m.model],
        ['状态', stateTitle(m.status)],
        ['调用时间', time(t.request_started_us ? Math.floor(t.request_started_us / 1000) : m.created_at)],
        ['首个推理片段', latency(t.first_reasoning_us)],
        ['首个正文片段', latency(t.first_content_us)],
        ['输入 token', usage.prompt_tokens],
        ['输出 token', usage.completion_tokens],
        ['总 token', usage.total_tokens],
      ]),
      controls(
        m.run_id && link('运行记录', 'runs', m.run_id),
        m.system_prompt_event_id && link(m.instruction_event_id ? '原系统指令' : '实际系统指令', 'events', m.system_prompt_event_id),
        m.instruction_event_id && link('追加的系统指令', 'events', m.instruction_event_id),
      ),
      data('发送的消息', messages, !hasImage),
      data('可用工具', m.tools || []),
      data('完整模型调用', m),
    ];
  }
  async function toolView(id) {
    const c = await activeRead('tool-calls/' + eid(id));
    const blocks = c.result?.content || [c.result];
    const images = Array.isArray(blocks) ? blocks.map(imageBlock).filter(Boolean) : [];
    const resultButtons = Array.isArray(blocks)
      ? blocks
          .map((part, index) => {
            if (!part) return null;
            return externalAction('读取结果 ' + (index + 1) + ' 原文', () =>
              activeRead('tool-calls/' + eid(id) + '/results/' + index + '/content'),
            );
          })
          .filter(Boolean)
      : [];
    const review = c.install_review;
    const proposed = review?.instances?.filter(i => i.service).map(i =>
      i.name + ' → ' + i.service.name + ' · ' + i.service.actions.join('、')).join('\n');
    const artifacts = review?.packages?.map(p =>
      [p.name + ' ' + p.version, p.source, 'SHA-256 ' + p.sha256].filter(Boolean).join('\n')).join('\n');
    const impact = review?.needs_admin ?
      '安装并核实发布后，仅将列出的操作授予此 Agent，并选入发起会话。其他会话与默认设置不变。' :
      '安装后，仅在当前已授权的范围内接入已发布的操作。';
    function approval(allow) {
      const op = client.uid();
      edit(
        review ? (allow ? '确认安装与授权' : '拒绝安装') : (allow ? '批准工具调用' : '拒绝工具调用'),
        [...(review ? [
          field('host', '目标设备', review.host + ' · ' + review.instance, 'text', {disabled:true}),
          field('packages', '安装包与摘要', artifacts, 'textarea', {disabled:true}),
          field('scope', '使用范围', review.agent_id + ' / ' + review.session_id, 'text', {disabled:true}),
          field('actions', '发布的操作', [proposed, review.tool_names?.join('、')].filter(Boolean).join('\n') || '仅安装包', 'textarea', {disabled:true, hint:impact}),
        ] : []), field('arguments', '本次调用参数', c.arguments || {}, 'json', { disabled: true })],
        async () => {
          await call(
            'tool-calls/' + eid(id) + '/approval',
            'POST',
            { allow, arguments: c.arguments },
            'approval-' + op,
          );
          await open('toolcall', id, { replace: true });
        },
        allow ? '确认批准' : '确认拒绝',
      );
    }
    const binding = c.binding || {};
    const toolName = window.LoomWorkspaces.toolLabel(c);
    return [
      facts([
        ['工具', toolName],
        ['工具 ID', toolName === c.tool_id ? undefined : c.tool_id],
        ['状态', stateTitle(c.status)],
        ['时间', time(c.created_at)],
        ['来源', c.source || c.external_dispatch?.service],
        ['OI 调用号', c.oi_call_id],
        ['Service', binding.service],
        ['成员发布名', binding.member],
        ['通道', binding.source?.channel],
        ['App', binding.source?.app],
        ['Action', binding.source?.action],
        ['绑定修订', c.binding_revision],
        ['目标设备', review?.host],
        ['安装包', artifacts],
        ['发布的操作', proposed],
        ['工具名称', review?.tool_names?.join('、')],
        ['授权给', review?.agent_id],
        ['发起会话', review?.session_id],
        ['接入结果', c.install_access?.state === 'selected' ? '已选入发起会话' : c.install_access?.reason],
        ['审批人', review?.needs_admin ? '管理员' : undefined],
        ['作业', c.job_id],
      ]),
      controls(
        c.run_id && link('运行记录', 'runs', c.run_id),
        c.session_id && link('会话详情', 'session', c.session_id),
      ),
      (review?.needs_admin ? identity.admin : identity.approve) &&
        ['awaiting_approval', 'pending_approval'].includes(c.status) &&
        controls(
          button(review?.needs_admin ? '批准安装与授权' : '批准', () => approval(true), 'desk-button primary'),
          button('拒绝', () => approval(false)),
        ),
      identity.source &&
        ['accepted', 'dispatched', 'unknown'].includes(c.status) &&
        controls(
          button('提交来源回执', () => {
            const key = client.uid();
            edit(
              '提交工具回执',
              [field('receipt', '回执', { status: 'completed', job_id: c.job_id, result: '' }, 'json')],
              async (v) => {
                await call('tool-calls/' + eid(id) + '/results', 'POST', v.receipt, key);
                await open('toolcall', id, { replace: true });
              },
              '提交',
            );
          }),
        ),
      data('调用参数', c.arguments, true),
      ...images,
      data('结果', c.result || c.error || c.status, !images.length),
      ...resultButtons,
      data('调用来源与完整记录', c),
    ];
  }
  async function eventView(id) {
    if (!id)
      return [
        controls(
          button('创建事件', () => {
            const key = client.uid();
            edit(
              '创建事件',
              [
                field('type', '类型', 'user.message', 'text', { required: true }),
                field('content', '正文', '', 'textarea', { required: true }),
              ],
              async (v) => {
                const e = await call('events', 'POST', v, key);
                await open('events', e.id, { replace: true });
              },
              '创建',
            );
          }),
        ),
        list((await activeRead('events')).reverse(), (e) => [
          e.type || '消息',
          e.id + ' · ' + time(e.created_at),
          e.source,
          move('events', e.id),
        ]),
      ];
    const [ev, ds] = await Promise.all([
      activeRead('events/' + eid(id)),
      activeRead('events/' + eid(id) + '/deliveries'),
    ]);
    const sub = node('div', '');
    return [
      facts([
        ['事件类型', ev.type],
        ['来源', ev.source],
        ['时间', time(ev.created_at)],
      ]),
      controls(
        ev.run_id && link('运行记录', 'runs', ev.run_id),
        ev.tool_call_id && link('工具原文', 'toolcall', ev.tool_call_id),
        ev.session_id && link('会话', 'session', ev.session_id),
      ),
      controls(
        button('投递事件', () => {
          const key = client.uid();
          edit(
            '投递事件',
            [
              field(
                'intent',
                '投递设置',
                { target: { agent_id: client.currentAgent() || '' }, action: 'start_run' },
                'json',
              ),
            ],
            async (v) => {
              const d = await call('events/' + eid(id) + '/deliveries', 'POST', v.intent, key);
              await open('eventDelivery', d.id);
            },
            '投递',
          );
        }),
      ),
      data('事件正文', ev.content ?? ev.result ?? ev, true),
      group(
        '投递',
        list(ds, (d) => [d.id, d.action, stateTitle(d.status), move('eventDelivery', d.id)]),
      ),
      controls(
        button('查看订阅处理', () =>
          edit(
            '查询订阅处理',
            [ident('instance', '插件实例'), ident('subscription', '订阅标识')],
            async (v) => {
              const result = await activeRead(
                'plugins/' + eid(v.instance) + '/subscriptions/' + eid(v.subscription) + '/events/' + eid(id),
              );
              sub.replaceChildren(data('订阅处理结果', result ?? '暂无处理记录', true));
            },
            '查询',
          ),
        ),
      ),
      sub,
      data('事件记录', ev),
    ];
  }
  async function deliveryView(id) {
    const d = await activeRead('event-deliveries/' + eid(id));
    return [
      facts([
        ['动作', d.action],
        ['状态', stateTitle(d.status || d.run_status)],
        ['受理时间', time(d.created_at)],
      ]),
      controls(
        d.run_id && link('查看 Run', 'runs', d.run_id),
        d.event_id && link('原始事件', 'events', d.event_id),
      ),
      data('投递记录', d, true),
    ];
  }
  async function noteReader(s, ref) {
    const key = ref.split(':').at(-1);
    const path = 'sessions/' + eid(s) + '/notes/' + eid(key);
    edit(
      '读取 Note',
      [
        field('start', '从第几行开始（可留空）', '', 'number'),
        field('end', '读到第几行（可留空）', '', 'number'),
      ],
      async (v) => {
        const q = new URLSearchParams();
        if (v.start) q.set('start_line', v.start);
        if (v.end) q.set('end_line', v.end);
        const n = await activeRead(path + '?' + q);
        byId('note-readout')?.replaceChildren(data(ref, n.body ?? n, true));
      },
      '读取',
    );
  }
  async function sessionView(id) {
    const path = 'sessions/' + eid(id);
    const [s, items, runs, usage] = await Promise.all([
      activeRead(path),
      activeRead(path + '/context/items'),
      activeRead(path + '/runs'),
      activeRead(path + '/usage').catch(()=>null),
    ]);
    const search = node('form', 'desk-controls'),
      input = node('input', 'desk-search');
    input.type = 'search';
    input.placeholder = '按笔记描述检索';
    input.setAttribute('aria-label', '按笔记描述检索');
    const submit = node('button', 'desk-button', '检索');
    submit.type = 'submit';
    search.append(input, submit);
    const results = node('div', ''),
      readout = node('div', '');
    readout.id = 'note-readout';
    let stamp = 0;
    async function loadNotes(cursor) {
      const requestId = ++stamp;
      const q = new URLSearchParams({ keyword: input.value.trim() });
      if (cursor) q.set('cursor', cursor);
      const out = await activeRead(path + '/notes?' + q);
      if (requestId !== stamp) return;
      const rows = list(
        out.items || [],
        (n) => [n.description, n.note_ref, n.line_count + ' 行', () => noteReader(id, n.note_ref)],
        '没有匹配的笔记',
      );
      if (!cursor) results.replaceChildren();
      else results.querySelector('.more-notes')?.remove();
      results.append(rows);
      if (out.next_cursor)
        results.append(button('更多笔记', () => loadNotes(out.next_cursor), 'desk-button more-notes'));
    }
    search.addEventListener('submit', (e) => {
      e.preventDefault();
      loadNotes().catch((err) => notice(err.message, true));
    });
    await loadNotes();
    function branch() {
      const op = client.uid();
      edit(
        '从历史位置创建分支',
        [field('at', '包含到第几条历史记录', items.length, 'number', { required: true })],
        async (v) => {
          const b = await call(path + '/branches', 'POST', { at: Number(v.at), idempotency_key: op });
          await openSessionFromConsole(b);
        },
        '创建分支',
      );
    }
    return [
      facts([
        ['Agent', s.agent_id],
        ['会话', id],
        ['历史记录', items.length],
        ['分支来源', s.parent_session_id],
      ]),
      controls(
        s.owner === identity.owner && client.canChat(s.agent_id) &&
          button('打开对话', () => client.chat(s.agent_id, s.id), 'desk-button primary'),
        items.length && button('创建分支', branch),
        s.parent_session_id && link('父会话', 'session', s.parent_session_id),
      ),
      externalAction('预览模型上下文', () => call(path + '/context/previews', 'POST', {})),
      group('会话用量', window.LoomUsage.sessionFacts(usage)),
      group('运行', runRows(runs,usage)),
      group('会话笔记', search, results, readout),
      data('历史及事件引用', items),
    ];
  }
  function dispatchForm(d) {
    const a = client.currentAgent();
    edit(
      d ? '编辑调度' : '创建调度',
      [
        ...(!d ? [ident('id', '规则 ID')] : []),
        field('enabled', '启用规则', d?.enabled ?? false, 'checkbox'),
        field(
          'trigger',
          '触发条件',
          d?.trigger || { type: 'event', source: 'user', event_type: 'message.created' },
          'json',
          {
            hint: '事件使用 type=event 和 source；定时使用 type=schedule 和 interval_seconds 或 cron、timezone。',
          },
        ),
        field('rule', '投递规则', d?.rule || { action: 'start_run', target: { agent_id: a || '' } }, 'json'),
      ],
      async (v) => {
        const r = await call(
          d ? 'dispatches/' + eid(d.id) : 'dispatches',
          d ? 'PATCH' : 'POST',
          { ...v, ...(d ? rev(d) : {}) },
          client.uid(),
        );
        await open('dispatches', r.id, { replace: true });
      },
    );
  }
  async function dispatchView(id) {
    if (!id)
      return [
        controls(button('创建调度', () => dispatchForm(null), 'desk-button primary')),
        list(await activeRead('dispatches'), (d) => [
          d.id,
          d.trigger?.type,
          d.enabled === false ? '已停用' : '已启用',
          move('dispatches', d.id),
        ]),
      ];
    const path = 'dispatches/' + eid(id);
    const [d, evals, ds] = await Promise.all([
      activeRead(path),
      activeRead(path + '/evaluations'),
      activeRead(path + '/deliveries'),
    ]);
    const out = node('div', '');
    const preview = () =>
      edit(
        '预览规则',
        [field('event', '样例事件', { source: 'user', type: 'message.created', content: '' }, 'json')],
        async (v) => {
          out.replaceChildren(data('预览结果', await call(path + '/previews', 'POST', v), true));
        },
        '预览',
      );
    return [
      controls(
        button('编辑规则', () => dispatchForm(d)),
        button('预览匹配', preview),
      ),
      out,
      facts([
        ['状态', d.enabled === false ? '已停用' : '已启用'],
        ['触发', d.trigger?.type],
        ['下次执行', time(d.next_due)],
      ]),
      data('触发条件与规则', { trigger: d.trigger, rule: d.rule }, true),
      data('评估记录', evals),
      group(
        '投递记录',
        list(ds, (d) => [d.id, d.action, stateTitle(d.status), move('eventDelivery', d.id)]),
      ),
    ];
  }
  async function hostView() {
    const [models, docs, templates] = await Promise.all([
      activeRead('models'),
      activeRead('docs'),
      activeRead('agent-templates'),
    ]);
    const results = [
      facts([
        ['账户', identity.subject],
        ['所属用户', identity.owner],
        ['角色', identity.admin ? '管理员' : '用户'],
        ['审批权限', identity.approve ? '已授权' : '未授权'],
      ]),
      group(
        '模型',
        list(models, (m) => [m.id, m.model, m.images ? '支持图像' : '文本']),
      ),
      data('Agent 模板', templates),
    ];
    if (identity.admin)
      results.push(
        group(
          'HOME 配置',
          data('目录诊断', await activeRead('catalog/diagnostics'), true),
          externalAction('应用 HOME 配置', () => call('catalog/apply', 'POST', {})),
        ),
      );
    const ext = Object.entries(paths).flatMap(([route, ops]) => {
      if (!route.startsWith('/api/extensions/') || new URL(route, location.origin).pathname !== route)
        return [];
      return Object.keys(ops)
        .filter((method) => ['get', 'post', 'patch', 'put', 'delete'].includes(method))
        .map((method) => ({ route, method: method.toUpperCase() }));
    });
    const out = node('div', '');
    results.push(
      group(
        '插件扩展入口',
        list(ext, (x) => [
          x.route,
          x.method,
          '',
          () =>
            edit(
              '调用 ' + x.method + ' ' + x.route,
              x.method === 'GET' ? [] : [field('body', '请求参数', {}, 'json')],
              async (v) => {
                const value = await call(x.route.slice('/api/'.length), x.method, v.body);
                out.replaceChildren(data('扩展结果', value, true));
              },
              '调用',
            ),
        ]),
        out,
      ),
      group(
        '宿主参考',
        ...docs.map((doc) => externalAction(String(doc), () => activeRead('docs/' + eid(doc)))),
      ),
    );
    return results;
  }
  async function agentToolView(ref) {
    const [agent, id] = JSON.parse(ref);
    const tools = await activeRead('agents/' + eid(agent) + '/tools');
    const t = tools.find((x) => x.id === id);
    if (!t) throw Error('工具已不可用');
    return [
      facts([
        ['工具', id],
        ['Agent', agent],
        ['说明', t.description],
        ['来源', t.source],
      ]),
      data('输入定义', t.input_schema, true),
      data('实际工具记录', t),
    ];
  }
  const workspaceViews = window.LoomWorkspaces.attachDesk({
    client, activeRead, open, button, edit, field, link, controls, data,
    getActor: () => identity, requestFor, rev,
  });
  const deviceApps = window.createLoomDeviceApps({
    client, node, button, open, link, edit, field, controls, facts, editor, getActor: () => identity,
  });
  const views = {
    overview: overviewView,
    discover: deviceApps.discover,
    devices: deviceApps.devices,
    sessions: sessionsView,
    oi: oiView,
    workspaces: workspaceViews.manage,
    agents: agentView,
    plugins: pluginsView,
    routes: routesView,
    tools: toolsView,
    sets: setsView,
    connections: connectionsView,
    agentTool: agentToolView,
    runs: runsView,
    modelcall: modelView,
    toolcall: toolView,
    events: eventView,
    eventDelivery: deliveryView,
    session: sessionView,
    dispatches: dispatchView,
    host: hostView,
    reply: async (id) => [data('回复与交付状态', await activeRead('replies/' + eid(id)), true)],
  };
  connect(null);
  return { reset, connect, open, close, imageBlock, configureAgent };
};
