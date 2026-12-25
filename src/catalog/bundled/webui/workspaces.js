window.LoomWorkspaces = (() => {
  'use strict';
  const node = (tag, cls, text) => {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text) n.textContent = text;
    return n;
  };
  const deviceLabel = host => /^host-[a-f0-9]{32}$/i.test(host) ? '设备 · ' + host.slice(-4) : '';
  function describeDevice(element, project) {
    if (deviceLabel(project.host)) element.title = [project.host, project.instance].filter(Boolean).join(' · ');
  }
  const projectLabel = p => {
    const label = p.name || p.workspace_ref;
    const device = deviceLabel(p.host);
    if (device) return label + '（' + device + '）';
    return !p.host || p.host === label ? label : p.host + ' / ' + label;
  };
  // History carries a small scope snapshot. Live calls can still be waiting
  // for dispatch, in which case the binding lives in the frozen directory.
  function toolLabel(call) {
    const id = call.tool_id;
    if (!id) return call.tool_call_id ? '工具调用 ' + call.tool_call_id.slice(-6) : '工具';
    const row = call.directory?.find(t => t.id === id);
    const binding = call.binding || row?.binding;
    const scope = row?.target || call.tool_scope || binding?.workspace?.alias || binding?.instance_ref;
    const dot = id.lastIndexOf('.');
    const member = id.slice(dot + 1);
    if (scope) return scope + ' · ' + (row?.model_name || member);
    if (dot === id.indexOf('.')) return id;
    return member;
  }
  function option(label, note, value, checked, update) {
    const row = node('label', 'ws-choice');
    const input = node('input');
    input.type = 'checkbox';
    input.checked = checked;
    input.value = value;
    input.addEventListener('change', () => update(input.checked));
    const copy = node('span');
    copy.append(node('strong', '', label));
    if (note) copy.append(node('small', '', note));
    row.append(input, copy);
    return row;
  }
  const selected = session => ({selection:session.selection || []});
  const defaults = agent => ({selection:agent.default_selection || []});
  const key = value => JSON.stringify(value.selection.map(({ref, actions}) =>
    JSON.stringify([ref, actions ? [...actions].sort() : null])).sort());
  const equal = (a, b) => key(a) === key(b);
  const changes = (a, b) => equal(a, b) ? {} : b;
  const byRef = items => new Map(items.map(item => [item.ref, item]));
  const appName = row => row.kind === 'workspace' ? 'Workspace' : row.app || '应用';
  const hostName = row => row.host_name || deviceLabel(row.host) || row.host;
  const displayName = row => row.name || row.target || appName(row);
  const label = row => [hostName(row), displayName(row)].filter(Boolean).join(' / ');
  const includes = (item, id) => !!item && (!item.actions || item.actions.includes(id));
  const subset = (a, b) => !!b && (!b.actions || !!a.actions && a.actions.every(id => b.actions.includes(id)));

  // Refresh and filtering can remove individual operations from view. Keep
  // their saved references until the user removes them or updates the grant.
  function missing(catalog, value) {
    const rows = byRef(catalog.capabilities);
    return value.selection.filter(item => {
      const row = rows.get(item.ref);
      return !row?.ready || (item.actions ?
        item.actions.some(id => !row.actions.some(action => action.id === id)) : !row.whole);
    });
  }

  function capabilityPicker({catalog, initial, preferred, allowed, admin, onChange, viewState = {}}) {
    const agent = allowed !== undefined;
    const columns = agent ? [['allow', '允许'], ['default', '默认']] : [['select', '选用']];
    const primary = byRef(initial.selection);
    const limits = byRef(allowed || []);
    const presets = byRef(preferred.selection);
    const element = node('div', 'cap-picker');
    element.dataset.mode = agent ? 'agent' : 'session';
    const button = (text, run, cls = 'desk-link') => {
      const item = node('button', cls, text);
      item.type = 'button';
      item.addEventListener('click', run);
      return item;
    };
    const explain = node('p', 'cap-guide', agent ?
      '允许决定可选范围，默认只影响新会话。展开可限定具体操作。' :
      '勾选整项会跟随以后获准的操作。展开可只选指定操作。');
    const toolbar = node('div', 'cap-toolbar');
    const views = node('div', 'cap-views');
    views.setAttribute('role', 'group');
    views.setAttribute('aria-label', '能力分组');
    viewState.view ||= 'app';
    for (const [id, name] of [['app', '按应用'], ['host', '按设备']]) {
      const tab = button(name, () => { viewState.view = id; render(); }, 'cap-view');
      tab.dataset.view = id;
      views.append(tab);
    }
    const input = node('input', 'cap-search');
    input.type = 'search';
    input.placeholder = '搜索应用、设备、项目或操作';
    input.setAttribute('aria-label', input.placeholder);
    input.value = viewState.query || '';
    input.addEventListener('input', () => { viewState.query = input.value; render(); });
    input.addEventListener('keydown', e => { if (e.key === 'Enter') e.preventDefault(); });
    toolbar.append(views, input);
    const bar = node('div', 'cap-bar');
    const summary = button('', () => { viewState.review = !viewState.review; render(); });
    summary.classList.add('cap-review');
    summary.title = '查看完整已选范围';
    bar.append(summary);
    if (!agent) {
      for (const [title, items] of [['恢复默认', presets], ['清空', new Map()]]) {
        bar.append(button(title, () => {
          viewState.touched = true;
          primary.clear();
          items.forEach((item, ref) => primary.set(ref, item));
          render();
        }));
      }
    }
    const list = node('div', 'cap-list');
    const legend = node('p', 'cap-guide', agent ?
      '整项会跟随以后获准的新操作。逐一勾选的操作保持固定。' :
      '每个项目只开放已授权的操作。');
    element.append(explain, toolbar, bar, list, legend);
    const expanded = viewState.expanded ||= new Set();
    const value = () => ({selection:[...primary.values()]});
    const update = (column, row, action, checked, mixed) => {
      viewState.touched = true;
      const set = column === 'allow' ? limits : primary;
      const item = set.get(row.ref);
      const scope = agent && column !== 'allow' ? limits.get(row.ref) : null;
      const whole = row.whole && !scope?.actions;
      const valid = row.actions.filter(a => !scope || includes(scope, a.id)).map(a => a.id);
      if (!action) {
        // A second click on a custom selection clears it. A mixed state
        // must never silently expand a restricted selection to the full row.
        if (!checked || mixed) set.delete(row.ref);
        else if (whole) set.set(row.ref, {ref:row.ref});
        else if (valid.length) set.set(row.ref, {ref:row.ref, actions:valid});
      } else {
        const ids = new Set(item?.actions || (item ? valid : []));
        if (checked) ids.add(action.id);
        else ids.delete(action.id);
        if (ids.size) set.set(row.ref, {ref:row.ref, actions:[...ids]});
        else set.delete(row.ref);
      }
      if (column === 'allow') {
        const grant = limits.get(row.ref), def = primary.get(row.ref);
        if (!grant) primary.delete(row.ref);
        else if (def && grant.actions) {
          const actions = grant.actions.filter(id => includes(def, id));
          if (actions.length) primary.set(row.ref, {ref:row.ref, actions});
          else primary.delete(row.ref);
        }
      }
      render();
    };
    function toggle(row, column, caption, action) {
      const item = (column === 'allow' ? limits : primary).get(row.ref);
      const limit = limits.get(row.ref);
      const selected = action ? includes(item, action.id) : !!item;
      const mixed = !action && !!item?.actions;
      const enabled = row.ready && (!action || !action.unavailable) &&
        (column !== 'default' || (action ? includes(limit, action.id) : limit));
      const whole = row.whole && (column !== 'default' || !limit?.actions);
      const wrap = node('label', 'cap-check');
      const box = node('input');
      box.type = 'checkbox';
      box.checked = selected && !mixed;
      box.indeterminate = mixed;
      box.disabled = (column === 'allow' && !admin) || (!enabled && (!selected || (action && !item?.actions)));
      box.dataset.col = column;
      box.dataset.focus = JSON.stringify([column, row.ref, action?.id]);
      const hint = !action && (mixed ? '清空指定操作' : !whole ? '限定为当前可选操作' : '整项');
      const title = [caption, label(row), action?.name || hint].filter(Boolean).join(' · ');
      box.setAttribute('aria-label', title);
      wrap.title = title;
      box.addEventListener('change', () => update(column, row, action, box.checked, mixed));
      wrap.append(box);
      return wrap;
    }
    function renderRow(row, group, query) {
      const active = primary.get(row.ref);
      const grant = limits.get(row.ref);
      const area = node('div', 'cap-row');
      area.dataset.ref = row.ref;
      area.dataset.host = row.host || '';
      area.dataset.app = appName(row);
      area.dataset.kind = row.kind;
      area.dataset.target = row.target || '';
      const heading = node('div', 'cap-line');
      const title = viewState.view === 'app' ? label(row) : [appName(row), displayName(row)]
        .filter((name, i, a) => name && a.indexOf(name) === i).join(' · ');
      const note = [multipleSites && row.instance, row.target || deviceLabel(row.host) || row.host];
      if (!agent && presets.has(row.ref)) note.push('默认');
      const showState = item => !item ? '' : item.actions ? '指定 ' + item.actions.length + ' 项' : '整项';
      if (agent && grant) note.push('允许' + showState(grant));
      if (active) note.push((agent ? '默认' : '已选') + showState(active));
      if (!row.ready || stale.has(row.ref)) {
        note.push(!row.ready ? '已离线或未获授权' : '原操作已不可用');
        area.classList.add('cap-stale');
      }
      const header = button('', () => {
        const open = header.getAttribute('aria-expanded') !== 'true';
        if (open) expanded.add(row.ref);
        else expanded.delete(row.ref);
        header.setAttribute('aria-expanded', String(open));
        actions.hidden = !open;
      }, 'cap-details');
      header.title = [row.instance, row.host, row.instance_ref].filter(Boolean).join(' · ');
      const actions = node('div', 'cap-actions');
      const matches = row.actions.some(a => query && a.name.toLowerCase().includes(query));
      const open = matches || expanded.has(row.ref);
      actions.hidden = !open;
      header.setAttribute('aria-expanded', String(open));
      header.append(node('strong', '', title), node('small', '', note.filter(Boolean).join(' · ')));
      heading.append(header);
      for (const [column, caption] of columns) heading.append(toggle(row, column, caption));
      const visible = new Map(row.actions.map(a => [a.id, a]));
      for (const id of [...(active?.actions || []), ...(grant?.actions || [])])
        if (!visible.has(id)) visible.set(id, {id, name:'原操作已不可用', unavailable:true});
      for (const action of visible.values()) {
        const line = node('div', 'cap-line');
        line.dataset.action = action.name;
        const name = node('span', '', action.name);
        if (query && action.name.toLowerCase().includes(query)) name.classList.add('cap-match');
        line.append(name);
        for (const [column, caption] of columns) line.append(toggle(row, column, caption, action));
        actions.append(line);
      }
      if (!visible.size) actions.append(node('p', 'cap-guide', '没有可用操作，取消勾选可移除此项。'));
      area.append(heading, actions);
      group.append(area);
    }
    const multipleSites = new Set(catalog.capabilities.map(row=>row.instance)).size > 1;
    const collapsed = viewState.collapsed ||= new Set();
    // Ref order is effectively random between installations. Keep the same
    // device order inside each application, and vice versa.
    const compare = new Intl.Collator('zh-CN', {numeric:true, sensitivity:'base'}).compare;
    const compareRows = (a, b) => {
      const secondary = viewState.view === 'app' ? hostName : appName;
      return compare(secondary(a), secondary(b)) || compare(displayName(a), displayName(b))
        || compare(a.target, b.target) || compare(a.ref, b.ref);
    };
    let stale;
    function render() {
      const active = document.activeElement?.dataset.focus;
      const current = value();
      const unavailable = missing(catalog, current);
      stale = new Set([...unavailable, ...missing(catalog, {selection:[...limits.values()]})].map(x=>x.ref));
      for (const tab of views.children) tab.setAttribute('aria-pressed', String(tab.dataset.view === viewState.view));
      summary.setAttribute('aria-pressed', String(!!viewState.review));
      const total = agent ? '允许 ' + limits.size + ' · 默认 ' + primary.size : '已选 ' + primary.size + ' 项';
      summary.textContent = viewState.review ? '返回全部 · ' + total : total + ' ›';
      input.disabled = !!viewState.review;
      const query = viewState.review ? '' : input.value.trim().toLowerCase();
      const rows = byRef(catalog.capabilities);
      for (const ref of [...limits.keys(), ...primary.keys()]) {
        if (!rows.has(ref)) rows.set(ref, {ref, ready:false, actions:[], name:'原选择不可用', app:'已失效', host:'已失效'});
      }
      const groups = new Map();
      for (const row of rows.values()) {
        if (viewState.review && !primary.has(row.ref) && !limits.has(row.ref)) continue;
        const app = appName(row);
        const terms = [app, row.kind === 'workspace' && '工作区', row.name, row.instance, row.target,
          row.host, row.host_name, ...row.actions.map(a => a.name)].filter(Boolean).join(' ').toLowerCase();
        if (query && !query.split(/\s+/).every(t => terms.includes(t))) continue;
        const byApp = viewState.view === 'app';
        const id = byApp ? app : JSON.stringify([row.instance, row.host]);
        if (!groups.has(id)) groups.set(id, {name:byApp ? app : hostName(row), rows:[]});
        groups.get(id).rows.push(row);
      }
      list.replaceChildren();
      for (const [key, {name, rows}] of [...groups].sort((a,b) => compare(a[1].name,b[1].name) || compare(a[0],b[0]))) {
        const group = node('section', 'cap-group');
        const title = node('div', 'cap-line cap-title');
        const id = viewState.view + ':' + key;
        const body = node('div');
        body.hidden = !query && !viewState.review && collapsed.has(id);
        const groupButton = button('', () => {
          body.hidden = !body.hidden;
          if (body.hidden) collapsed.add(id); else collapsed.delete(id);
          groupButton.setAttribute('aria-expanded', String(!body.hidden));
        }, 'cap-toggle');
        groupButton.append(node('strong', '', name));
        groupButton.setAttribute('aria-expanded', String(!body.hidden));
        title.append(groupButton);
        for (const [,caption] of columns) title.append(node('span', '', caption));
        group.append(title, body);
        for (const row of rows.sort(compareRows)) renderRow(row, body, query);
        list.append(group);
      }
      if (!groups.size) list.append(node('p', 'cap-empty', viewState.review ? '尚未选择能力。' :
        query ? '没有匹配项，试试其他关键词。' : '当前没有可选能力。'));
      if (active) Array.from(list.querySelectorAll('input')).find(n => n.dataset.focus === active)?.focus({preventScroll:true});
      onChange?.(current, unavailable);
    }
    render();
    return {element, apply(patch) {
      if (admin && !equal({selection:allowed}, {selection:[...limits.values()]}))
        patch.allowed_selection = [...limits.values()];
      if (!equal(initial, value())) patch.default_selection = value().selection;
    }};
  }
  function choices(container, catalog, initial, preferred, onChange, viewState) {
    const control = capabilityPicker({catalog, initial, preferred, onChange, viewState});
    container.replaceChildren(control.element);
  }
  function attachDesk({client, activeRead, open, button, edit, field, link, controls, data, getActor, requestFor, rev}) {
    const eid = encodeURIComponent;
    async function access(agent, read) {
      const actor = getActor(), path = 'agents/' + eid(agent.id);
      const capabilities = await read(path + '/capabilities' + (actor.admin ? '?all=true' : ''));
      // When policy comes from device grants, an omitted list is distinct
      // from an explicit empty list. Only persist a policy on a real edit.
      const granted = agent.allowed_selection ??
        (actor.admin ? await read(path + '/capabilities') : capabilities).map(row => row.whole ?
          {ref:row.ref} : {ref:row.ref, actions:row.actions.map(action => action.id)});
      const initial = defaults(agent);
      return capabilityPicker({
        catalog:{capabilities}, initial, preferred:initial,
        allowed:granted, admin:actor.admin,
      });
    }

    const actionPath = (host, action) => 'workspace-managers/' + eid(host.instance) + '/' +
      eid(host.instance_ref) + '/' + action;
    const can = (host, action) => !!host.instance_ref && host.ready && host.actions?.includes(action);
    const read = (host, action, args = {}) => activeRead(actionPath(host, action), {method:'POST', body:args});

    async function admit(host, project) {
      const actor = getActor();
      const path = 'settings/' + eid(host.instance);
      const settings = await activeRead(path);
      if (settings.auto_workspaces === false) {
        const admitted = new Set(settings.admitted_workspaces || []);
        if (!admitted.has(project.workspace_ref)) {
          admitted.add(project.workspace_ref);
          await requestFor(actor, path, 'PATCH', {...rev(settings), admitted_workspaces:[...admitted]});
        }
      }
      if (actor !== getActor()) return;
      await client.reloadAgents();
      await open('workspaces', undefined, {replace:true});
    }

    // The key belongs to one user intent. Retry an ambiguous response with the
    // same key, but never accidentally reuse it after changes to the form.
    function mutation(host, action) {
      const actor = getActor();
      let key, signature;
      return async args => {
        const body = JSON.stringify(args);
        if (signature !== body) { signature = body; key = client.uid(); }
        const result = await requestFor(actor, actionPath(host, action), 'POST', {...args, _request_id:key});
        if (getActor() !== actor) return;
        await client.reloadAgents();
        await open('workspaces', undefined, {replace:true,
          message:result?.error || ''});
      };
    }

    async function workspaceForm(host, saved) {
      const actor = getActor();
      const existing = !!saved;
      const record = existing && can(host, 'get_workspace') ?
        await read(host, 'get_workspace', {workspace_id:saved.workspace_id}) : saved;
      const info = await read(host, 'list_available_apps', record ? {environment:record.environment} : {});
      if (actor !== getActor()) return;
      const environments = info.environments || [];
      if (!environments.length) throw Error('这台主机没有获准使用的环境，请先在 OIC 中配置。');
      const env = record?.environment || environments[0].id;
      const box = node('div', 'ws-apps');
      let selected = new Set(record?.apps || []), pending = false, generation = 0;
      function render(apps) {
        pending = false;
        box.replaceChildren();
        const table = new Map(apps.map(app => [app.code, app]));
        for (const code of selected) if (!table.has(code)) table.set(code, {code, missing:true});
        for (const app of table.values()) {
          const sub = app.missing ? '该环境不可用，请取消勾选或切换环境' :
            [app.version, app.actions?.length && app.actions.length + ' 个操作'].filter(Boolean).join(' · ');
          const row = option(app.code, sub, app.code, selected.has(app.code), enabled => {
            if (enabled) selected.add(app.code);
            else selected.delete(app.code);
          });
          if (app.missing) row.classList.add('ws-unavailable');
          box.append(row);
        }
        if (!table.size) box.append(node('p', 'ws-explain', '没有适配此环境的 App。请先在 OIC 安装。'));
      }
      async function load(id) {
        const n = ++generation;
        pending = true;
        box.replaceChildren(node('p', 'ws-explain', '正在查找可用 App…'));
        try {
          const result = await read(host, 'list_available_apps', {environment:id});
          if (n === generation && actor === getActor()) render(result.apps || []);
        } catch (e) {
          if (n === generation) box.replaceChildren(node('p', 'oi-notice', e.message),
            button('重试', () => load(id), 'desk-link'));
        }
      }
      const appPicker = {element: box, read() {
        if (pending) throw Error('请等待 App 列表加载完成。');
        if (box.querySelector('.ws-unavailable input:checked')) throw Error('请移除当前环境中不可用的 App。');
        return [...selected];
      }};
      const send = mutation(host, existing ? 'update_workspace' : 'create_workspace');
      edit(existing ? '编辑工作区' : '新建工作区', [
        field('name', '名称', record?.name || '', 'text', {required:true, hint:host.instance + ' / ' + host.host}),
        field('environment', '执行环境', env, 'select', {
          required:true, options:environments.map(e => [e.id, e.name || e.id]),
        }),
        field('directory', '项目子目录', record?.directory || '', 'text',
          {placeholder:'例如 projects/loom-one', hint:'使用相对于所选环境的目录。留空使用环境根目录。'}),
        field('apps', '可用 App', appPicker, 'custom'),
        field('alias', '工作区目标别名', record?.alias || '', 'text',
          {maxLength:40, placeholder:'留空自动生成', hint:'支持字母、数字、下划线和连字符。别名用于 target，修改显示名不影响它。'}),
      ], async values => {
        values.name = values.name.trim();
        values.directory = values.directory.trim();
        values.alias = values.alias.trim();
        if (!values.name) throw Error('请填写工作区名称。');
        if (!values.alias) delete values.alias;
        if (!existing) return send(values);
        const changes = Object.fromEntries(Object.entries(values)
          .filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(record[k] ?? '')));
        if (Object.keys(changes).length)
          await send({workspace_id:record.workspace_id, revision:record.revision, changes});
      }, existing ? '保存' : '创建');
      const picker = document.querySelector('#desk-form [name=environment]');
      picker.onchange = () => load(picker.value);
      if (existing) render(info.apps || []);
      else await load(env);
    }

    function confirm(host, p, action, title) {
      const send = mutation(host, action);
      const related = (p.sessions || []).map(s => s.title || s.id);
      const message = action === 'delete_workspace' ?
        '将停止项目操作并释放项目实例，文件会保留。同名重建无法恢复这些会话的绑定。' :
        '将停止这个项目的实例，保留工作区定义和文件。';
      edit(title, [field('name', '工作区', host.host + ' / ' + (p.name || p.workspace_id), 'text',
        {disabled:true, hint:message + (related.length ? ' 涉及当前账号的会话 ' + related.join('、') : '')})],
        () => send({workspace_id:p.workspace_id}), title);
    }

    const statusNames = {ready:'已就绪',partial:'部分可用',stopped:'已停止',failed:'启动失败',empty:'未选择 App',
      starting:'启动中',stopping:'停止中',offline:'离线',pending:'准备中',unavailable:'执行入口不可用'};
    function projectCard(host, p) {
      const card = node('article', 'oi-instance ws-card');
      card.dataset.workspace = p.workspace_id || p.workspace_ref;
      const top = node('div', 'oi-instance-head');
      const title = node('div');
      title.append(node('h4', '', p.name || p.workspace_ref || p.workspace_id),
        node('small', '', [p.target || p.alias, p.environment, p.directory].filter(Boolean).join(' · ')));
      // A host without a management instance can still execute a project. Only
      // its execution entry tells us whether that workspace is available.
      const status = p.status || (p.ready ? 'ready' : 'unavailable');
      top.append(title, node('span', 'oi-state ' + (p.ready ? 'ready' : ''), statusNames[status] || status));
      card.append(top);
      if (p.error) card.append(node('p', 'oi-notice', p.error));
      if (p.status === 'ready' && !p.ready)
        card.append(node('p', 'oi-notice', '主机已就绪，当前连接尚无可用的执行入口。请核对授权或刷新目录。'));
      if (p.admitted === false && p.workspace_ref) {
        const enable = button('接入工作区', () => admit(host, p), 'desk-button primary');
        enable.disabled = !p.ready;
        card.append(node('p','ws-explain','自动接入已关闭，此项目尚未进入会话选择器。'), controls(enable));
      }
      const apps = node('div', 'ws-instances');
      for (const i of p.instances || []) {
        const line = node('div');
        line.append(node('span', 'oi-state ' + (i.ready ? 'ready' : ''), i.app),
          node('small', '', i.error || (i.ready ? (i.actions || []).length + ' 个操作' : '未就绪')));
        apps.append(line);
      }
      if (!apps.childElementCount && p.apps?.length) apps.append(node('span', '', p.apps.join(' · ')));
      if (apps.childElementCount) card.append(apps);
      const detail = node('details', 'ws-detail');
      detail.append(node('summary', '', '来源与会话 · ' + (p.sessions || []).length),
        node('small', '', '工作区 ID  ' + (p.workspace_id || p.workspace_ref)),
        node('small', '', '执行实例  ' + (p.instance_ref || '暂无可用入口')));
      if (p.actions?.length) detail.append(node('small', '', '操作  ' + p.actions.join('、')));
      for (const s of p.sessions || []) detail.append(link(s.title || s.id, 'session', s.id));
      if (p.instances?.length) detail.append(data('实例与修订', {
        revision:p.revision, binding_revision:p.binding_revision,
        desired_state:p.desired_state, instances:p.instances,
      }));
      card.append(detail);
      if (p.workspace_id && p.revision) {
        const actions = controls();
        if (can(host,'update_workspace') && can(host,'list_available_apps'))
          actions.append(button('编辑', () => workspaceForm(host, p)));
        if (can(host,'start_workspace') && status !== 'ready') {
          const start = mutation(host,'start_workspace');
          actions.append(button(status === 'stopped' ? '启动' : '重试', () => start({workspace_id:p.workspace_id})));
        }
        if (can(host,'stop_workspace') && status !== 'stopped')
          actions.append(button('停止', () => confirm(host, p, 'stop_workspace', '停止工作区')));
        if (can(host,'delete_workspace'))
          actions.append(button('删除', () => confirm(host, p, 'delete_workspace', '删除工作区'), 'desk-link ws-delete'));
        if (actions.childElementCount) card.append(actions);
      }
      return card;
    }

    async function hostView(host) {
      const view = node('section', 'ws-host');
      const head = node('div', 'oi-connection');
      const title = node('div');
      title.append(node('h3', '', deviceLabel(host.host) || host.host || host.instance),
        node('p', '', [host.instance, host.instance_ref || '仅执行'].join(' · ')));
      describeDevice(title, host);
      head.append(title);
      if (can(host, 'create_workspace') && can(host, 'list_available_apps'))
        head.append(button('新建工作区', () => workspaceForm(host), 'desk-button primary'));
      view.append(head);
      if (host.error) view.append(node('p', 'oi-notice', host.error));
      const projects = new Map((host.projects || []).map(p => [p.workspace_id || p.workspace_ref, p]));
      if (can(host, 'list_workspaces')) {
        try {
          const rows = [];
          let cursor;
          const seen = new Set();
          do {
            if (seen.has(cursor)) throw Error('工作区目录返回了重复的游标。');
            seen.add(cursor);
            const result = await read(host, 'list_workspaces', {cursor, limit:100});
            rows.push(...result.workspaces);
            cursor = result.next_cursor;
          } while (cursor);
          for (const row of rows) {
            const p = projects.get(row.workspace_id);
            projects.set(row.workspace_id, {...row, alias:p?.alias || row.alias, target:p?.target, error:row.error || p?.error,
              ready:p?.ready, instance_ref:p?.instance_ref, admitted:p?.admitted,
              actions:p?.actions, sessions:p?.sessions || row.sessions, workspace_ref:p?.workspace_ref});
          }
        } catch (e) {
          view.append(node('p', 'oi-notice', '读取管理目录失败。' + e.message));
        }
      }
      const cards = node('div', 'oi-instances');
      for (const p of projects.values()) cards.append(projectCard(host, p));
      if (!cards.childElementCount && !view.querySelector('.oi-notice'))
        cards.append(node('p', 'desk-empty', '此主机还没有工作区。'));
      view.append(cards);
      return view;
    }

    function deviceInvitation(agentId, pageSignal, refreshHosts) {
      const card = node('section', 'oi-instance device-join');
      const header = node('div', 'oi-connection');
      const title = node('div');
      title.append(node('h3', '', '接入 Windows 设备'),
        node('p', '', '在设备上选择文件夹和权限，接入后可在新会话中选择工作区。'));
      header.append(title);
      card.append(header);
      const target = node('select');
      target.id = 'device-agent';
      for (const agent of client.listAgents().filter(a => client.canChat(a.id)))
        target.add(new Option(agent.name || agent.id, agent.id, false, agent.id === agentId));
      if (!target.length) {
        header.append(link('先创建可对话的 Agent', 'agents'));
        return card;
      }
      const label = node('label', 'device-agent', 'Agent');
      label.append(target);
      const add = button('添加设备', invite, 'desk-button primary');
      add.id = 'device-add';
      const plus = node('span', 'icon icon-plus');
      plus.setAttribute('aria-hidden', 'true');
      add.prepend(plus);
      const actions = controls(label, add);
      header.append(actions);
      const status = node('span', 'oi-state');
      status.id = 'device-status';
      status.setAttribute('role', 'status');
      const body = node('div', 'device-instructions');
      const footer = node('div', 'oi-connection');
      card.append(body, footer);
      target.onchange = () => {
        footer.replaceChildren();
        add.classList.add('primary');
      };

      function report(state, message, action) {
        if (status.dataset.state === state && status.textContent === message) return;
        status.dataset.state = state;
        status.removeAttribute('title');
        status.textContent = message;
        status.classList.toggle('ready', state === 'ready');
        add.classList.toggle('primary', state !== 'ready');
        footer.replaceChildren(status);
        if (action) footer.append(action);
      }

      async function invite() {
        const id = target.value, path = 'agents/' + eid(id) + '/device-invitations';
        const controller = new AbortController();
        const signal = AbortSignal.any([pageSignal, controller.signal]);
        const request = (url, options) => client.request(url, {...options,
          signal:AbortSignal.any([signal, AbortSignal.timeout(20000)])});
        const command = node('input');
        command.id = 'device-command';
        command.type = 'password';
        command.autocomplete = 'off';
        command.spellcheck = false;
        command.readOnly = true;
        command.setAttribute('aria-label', 'PowerShell 命令');
        let poll, expiry;
        // The command lives only in this panel. Leaving it also stops in-flight
        // requests, so a late reply cannot update a different view or account.
        signal.addEventListener('abort', () => {
          clearTimeout(poll);
          clearTimeout(expiry);
          command.value = '';
          body.replaceChildren();
          footer.replaceChildren();
          target.disabled = add.hidden = false;
        }, {once:true});
        window.addEventListener('pagehide', () => controller.abort(), {signal});
        function finish(state, message, action) {
          controller.abort();
          report(state, message, action);
        }
        const expired = () => finish('expired', '命令已过期，请重新添加设备。');
        const close = button('关闭', () => controller.abort(), 'desk-link');
        const waiting = () => report('waiting', '等待设备连接，完成后会自动更新。', close);
        target.disabled = add.hidden = true;
        report('creating', '正在生成一次性命令…', close);
        try {
          const invitation = await request(path, {method:'POST', body:{}});
          if (signal.aborted) return;
          const deadline = Date.parse(invitation.expires_at);
          if (!Number.isFinite(deadline) || !invitation.host_id || typeof invitation.command !== 'string' ||
              !invitation.command.trim() || /[\r\n]/.test(invitation.command))
            return finish('error', '未收到有效的设备邀请，请重试。');
          if (deadline <= Date.now()) return expired();
          expiry = setTimeout(expired, deadline - Date.now());
          command.value = invitation.command;
          const reveal = button('显示', () => {
            const show = command.type === 'password';
            command.type = show ? 'text' : 'password';
            reveal.textContent = show ? '隐藏' : '显示';
            if (show) command.select();
          }, 'desk-link');
          const until = new Date(deadline).toLocaleTimeString('zh-CN', {hour12:false});
          const warning = '命令含一次性凭据，请勿分享。有效至本地时间 ' + until + '。';
          const help = node('p', 'ws-explain', warning);
          help.setAttribute('role', 'status');
          const copy = button('复制命令', async () => {
            if (deadline <= Date.now()) return expired();
            try {
              await window.LoomText.copyText(command.value, copy);
              copy.textContent = '已复制';
              help.textContent = warning;
            } catch {
              copy.textContent = '重新复制';
              help.textContent = '复制失败，请显示命令后手动复制整行。' + warning;
            }
          }, 'desk-button primary');
          copy.id = 'device-copy';
          const row = controls(command, reveal, copy);
          row.classList.add('device-command');
          body.append(node('strong', '', '1. 在要接入的设备上打开 PowerShell，粘贴并运行这行命令。'),
            row, help, node('strong', '', '2. 按设备上的提示选择项目文件夹，确认允许的操作。'));
          waiting();
          copy.focus({preventScroll:true});
          check(path + '/' + eid(invitation.host_id));
        } catch (e) {
          if (!signal.aborted) finish('error', e.status ? '无法生成命令。' + e.message :
            '暂时无法连接设备接入服务，请检查网络后重试。');
        }

        async function check(url) {
          try {
            const {state, workspace} = await request(url);
            if (signal.aborted) return;
            if (state === 'ready') {
              const start = button('新建会话', () => client.newChat(id, {showPicker:true}), 'desk-button primary');
              start.id = 'device-new-session';
              const name = workspace ? projectLabel(workspace) : '设备';
              finish('ready', name + ' 已就绪。新建会话时可勾选工作区。', start);
              if (workspace) describeDevice(status, workspace);
              refreshHosts(workspace);
              client.reloadAgents().catch(() => {
                if (start.isConnected) status.textContent = name + ' 已就绪。目录刷新失败，请在新建会话时重试。';
              });
              return;
            }
            if (state !== 'waiting') return finish('error', '无法确认设备状态，请检查设备上的提示。');
            waiting();
          } catch (e) {
            if (signal.aborted) return;
            if (e.status === 410) return expired();
            if (e.status === 403 || e.status === 404) return finish('error', '设备邀请不可用，请检查权限后重试。');
            report('retrying', '暂时无法读取设备状态，正在重试…', close);
          }
          poll = setTimeout(() => check(url), 2500);
        }
      }
      return card;
    }

    async function manage(_, refreshing, {agentId = client.currentAgent(), signal}) {
      const directory = node('div', 'oi-workspace');
      const head = node('div', 'oi-connection');
      head.append(node('h3', '', '工作区'), controls(
        link('发现应用', 'discover'), link('我的设备', 'devices'), link('OI 连接与授权', 'oi'),
      ));
      let revision = 0;
      async function refresh(joined) {
        const turn = ++revision;
        try {
          const managers = await activeRead('workspace-managers');
          if (signal.aborted || turn !== revision) return;
          if (joined) {
            const index = managers.findIndex(m => m.instance === joined.instance && m.host === joined.host);
            if (index > 0) managers.unshift(...managers.splice(index, 1));
          }
          const hosts = await Promise.all(managers.map(hostView));
          if (signal.aborted || turn !== revision) return;
          if (!hosts.length) hosts.push(node('p', 'desk-empty', '暂无工作区。可添加设备，或在「OI 连接与授权」中接入已有项目。'));
          directory.replaceChildren(...hosts);
        } catch (e) {
          if (!signal.aborted && turn === revision)
            directory.replaceChildren(controls(node('p', 'oi-notice', '工作区目录读取失败。' + e.message), button('重试', refresh)));
        }
      }
      // A slow or offline manager must not block the first device invitation.
      directory.append(node('p', 'desk-empty', '正在读取工作区…'));
      const loading = refresh();
      if (refreshing) await loading; // Preserve scroll position when refreshing an existing directory.
      return [deviceInvitation(agentId, signal, refresh), head, directory];
    }
    return {manage, access};
  }
  return {label, byRef, subset, toolLabel, selected, defaults, changes, equal, missing, choices, attachDesk};
})();
