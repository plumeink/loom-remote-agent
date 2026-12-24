/* Workspace and Service selections are separate, unordered sets of stable identifiers. */
window.LoomWorkspaces = (() => {
  'use strict';
  const node = (tag, cls, text) => {
    const n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text) n.textContent = text;
    return n;
  };
  const projectKey = p => JSON.stringify([p.instance, p.workspace_ref]);
  const projectRef = ({instance, workspace_ref}) => ({instance, workspace_ref});
  const deviceLabel = host => /^host-[a-f0-9]{32}$/i.test(host) ? '设备 · ' + host.slice(-4) : '';
  const projectLabel = p => {
    const label = p.name || p.workspace_ref;
    const device = deviceLabel(p.host);
    if (device) return label + '（' + device + '）';
    return !p.host || p.host === label ? label : p.host + ' / ' + label;
  };
  const projectTitle = p => deviceLabel(p.host) ? p.name || p.workspace_ref : projectLabel(p);
  const projectNote = p => [p.host_name || deviceLabel(p.host) || p.instance, p.host_os,
    p.target || (p.alias && !deviceLabel(p.alias) && p.alias)].filter(Boolean).join(' · ');
  function describeDevice(element, project) {
    if (deviceLabel(project.host)) element.title = [project.host, project.instance].filter(Boolean).join(' · ');
  }
  const serviceLabel = s => s.name || s.service || s.id;
  // History carries a small scope snapshot. Live calls can still be waiting
  // for dispatch, in which case the binding lives in the frozen directory.
  function toolLabel(call, projects = []) {
    const id = call.tool_id;
    if (!id) return call.tool_call_id ? '工具调用 ' + call.tool_call_id.slice(-6) : '工具';
    const row = call.directory?.find(t => t.id === id);
    const binding = call.binding || row?.binding;
    const scope = row?.target || call.tool_scope || binding?.workspace?.alias || binding?.service;
    const dot = id.lastIndexOf('.');
    const member = id.slice(dot + 1);
    if (scope) return scope + ' · ' + (row?.model_name || member);
    if (dot === id.indexOf('.')) return id;
    const set = id.slice(0, dot);
    // A Service can be shared. Never guess the workspace from the active selection.
    const matches = projects.filter(p => p.instance + '.' + p.service === set && p.actions?.includes(member));
    const target = matches.length === 1 && (matches[0].target || matches[0].alias);
    return target ? target + ' · ' + member : member;
  }
  const defaultServices = services => services.filter(s => s.kind === 'ordinary' || s.kind === 'device-app').map(s => s.id);
  const serviceNote = s => [s.kind === 'host-manager' && '设备管理', s.kind === 'device-app' && '设备应用', s.instance, s.host, s.name && s.name !== s.service && s.service].filter(Boolean).join(' · ') || s.id;

  // Only accept an unambiguous alias announced by the same OIS. In particular,
  // a display name, directory, Host or new project using an old name isn't an alias.
  function resolved(refs, projects = []) {
    if (!refs.length) return [];
    const current = new Set(projects.map(projectKey));
    const aliases = new Map();
    for (const p of projects) if (p.legacy_workspace_ref) {
      const key = projectKey({instance:p.instance, workspace_ref:p.legacy_workspace_ref});
      aliases.set(key, aliases.has(key) ? null : p);
    }
    return refs.map(p => projectRef(current.has(projectKey(p)) ? p : aliases.get(projectKey(p)) || p));
  }
  function defaults(agent, services, projects) {
    return {
      workspaces: resolved(agent.default_workspaces ?? (agent.default_workspace ? [agent.default_workspace] : []), projects),
      services: agent.default_services ?? defaultServices(services),
    };
  }
  function selected(session, services, projects) {
    return {
      workspaces: resolved(session.workspaces ?? (session.workspace ? [session.workspace] : []), projects),
      services: session.services ?? defaultServices(services),
    };
  }
  function changes(a, b) {
    const same = (x, y) => JSON.stringify([...x].sort()) === JSON.stringify([...y].sort());
    const patch = {};
    if (!same(a.workspaces.map(projectKey), b.workspaces.map(projectKey))) patch.workspaces = b.workspaces;
    if (!same(a.services, b.services)) patch.services = b.services;
    return patch;
  }
  const equal = (a, b) => !Object.keys(changes(a, b)).length;

  function indexCatalog(catalog) {
    const projects = new Map(catalog.projects.map(p => [projectKey(p), p]));
    const services = new Map(catalog.services.map(s => [s.id, s]));
    const missing = selection => ({
      workspaces: selection.workspaces.filter(p => !projects.has(projectKey(p))),
      services: selection.services.filter(id => !services.has(id)),
    });
    return {projects, services, missing};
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
  function section(title) {
    const box = node('fieldset', 'ws-section');
    box.append(node('legend', '', title));
    return box;
  }

  // Selection is keyed by identity, never by row index. A refresh may insert or
  // remove rows while this dialog is open.
  function choices(container, catalog, initial, preferred, change) {
    const projects = new Map(initial.workspaces.map(p => [projectKey(p), projectRef(p)]));
    const services = new Set(initial.services);
    const defaults = new Set(preferred.workspaces.map(projectKey));
    const {projects:selectedProjects, services:selectedServices, missing} = indexCatalog(catalog);
    const update = () => {
      const next = {workspaces:[...projects.values()], services:[...services]};
      change(next, missing(next));
    };
    const projectBox = section('工作区');
    const serviceBox = section('其他服务');
    const managers = section('工作区管理权限');
    managers.append(node('p', 'ws-explain', '仅在需要用 Agent 创建、修改或停用工作区时勾选。'));
    const devices = section('设备管理权限');
    devices.append(node('p', 'ws-explain', '允许本次会话使用已授权的设备管理操作，包括可能的应用安装。'));
    for (const [k, project] of selectedProjects) {
      const row = option(projectTitle(project), projectNote(project), k, projects.has(k), yes => {
        if (yes) projects.set(k, projectRef(project));
        else projects.delete(k);
        update();
      });
      describeDevice(row, project);
      if (defaults.has(k)) row.append(node('small', 'ws-default', '默认'));
      projectBox.append(row);
    }
    for (const [id, s] of selectedServices) {
      const row = option(serviceLabel(s), serviceNote(s), id, services.has(id), yes => {
        if (yes) services.add(id);
        else services.delete(id);
        update();
      });
      if (preferred.services.includes(id)) row.append(node('small', 'ws-default', '默认'));
      (s.kind === 'host-manager' ? devices : s.kind === 'manager' ? managers : serviceBox).append(row);
    }
    function unavailable(target, title, id, selection) {
      const row = option(title, '已不可用，取消勾选可移除', id, true, () => {
        selection.delete(id);
        row.remove();
        update();
      });
      row.classList.add('ws-unavailable');
      target.append(row);
    }
    for (const [k,p] of projects) if (!selectedProjects.has(k))
      unavailable(projectBox, p.instance + ' / ' + p.workspace_ref, k, projects);
    for (const id of services) if (!selectedServices.has(id)) unavailable(serviceBox, id, id, services);
    container.replaceChildren();
    for (const box of [projectBox, serviceBox, managers, devices])
      if (box.querySelector('input')) container.append(box);
    if (container.childElementCount) {
      const actions = node('div', 'ws-actions');
      const reset = (text, value) => {
        const b = node('button', 'desk-link', text);
        b.type = 'button';
        b.onclick = () => choices(container, catalog, value, preferred, change);
        actions.append(b);
      };
      reset('恢复 Agent 默认', preferred);
      reset('全部清空', {workspaces:[], services:[]});
      container.append(actions);
    }
    update();
  }

  // Keep the ordinary tool binder intact. This editor only grants or revokes
  // whole OI Services except for device management, which is action-specific.
  function accessControl(agent, projects, catalog, granted, admin) {
    const root = node('div', 'ws-access');
    root.append(node('p', 'ws-access-guide', admin ?
      '「允许」决定这个 Agent 的会话可以使用哪些工作区和服务。「默认」决定新会话自动使用哪些，已有会话不变。' :
      '可用范围由管理员设置。新会话自动使用你勾选的默认项，已有会话不变。'));
    const policy = node('select');
    policy.name = 'workspace_policy';
    policy.setAttribute('aria-label', '允许使用的工作区');
    for (const [id,label] of [['all','全部已接入的工作区（含新增）'],['selected','仅指定工作区'],['none','不使用工作区']])
      policy.add(new Option(label, id));
    policy.value = agent.workspace_policy || 'all';
    policy.disabled = !admin;
    const workspaceBox = section('工作区');
    const preferred = defaults(agent, granted, projects);
    const initial = new Set(preferred.workspaces.map(projectKey));
    const permitted = resolved(agent.allowed_workspaces || [], projects);
    const allowed = policy.value === 'all' ? new Set(initial) : new Set(permitted.map(projectKey));
    const current = new Map(projects.map(p => [projectKey(p), p]));
    const rows = new Map(current);
    for (const p of [...permitted, ...preferred.workspaces])
      if (!rows.has(projectKey(p))) rows.set(projectKey(p), p);
    workspaceBox.append(policy);
    if (!rows.size) workspaceBox.append(node('p', 'ws-explain', '暂无可用工作区。'));
    root.append(workspaceBox);
    function checkbox(text, checked) {
      const wrap = node('label');
      const input = node('input');
      input.type = 'checkbox';
      input.checked = checked;
      wrap.append(input, text);
      return {wrap, input};
    }
    function permission(box, label, note, enabled, preferred, available, mayDefault = true) {
      const row = node('div', 'ws-permission');
      row.setAttribute('role', 'group');
      row.setAttribute('aria-label', label);
      const copy = node('div');
      copy.append(node('strong', '', label), node('small', '', available ? note : note + ' · 未列出'));
      const allow = checkbox('允许', enabled), preset = checkbox('默认', preferred);
      allow.input.disabled = !admin || (!available && !enabled);
      const sync = () => {
        if (!allow.input.checked) preset.input.checked = false;
        preset.input.disabled = !allow.input.checked || (!available && !preset.input.checked);
      };
      allow.input.addEventListener('change', sync);
      sync();
      row.append(copy, allow.wrap);
      if (mayDefault) row.append(preset.wrap);
      box.append(row);
      return {allow:allow.input, preset:preset.input, sync, copy};
    }
    const projectRows = [...rows].map(([key, p]) => {
      const entry = permission(workspaceBox, projectTitle(p), projectNote(p), true, initial.has(key), current.has(key));
      describeDevice(entry.copy, p);
      const apply = () => {
        entry.allow.checked = policy.value === 'all' || (policy.value === 'selected' && allowed.has(key));
        entry.allow.disabled = !admin || policy.value !== 'selected' || (!current.has(key) && !allowed.has(key));
        entry.sync();
      };
      entry.allow.addEventListener('change', () => {
        if (entry.allow.checked) allowed.add(key);
        else allowed.delete(key);
      });
      apply();
      policy.addEventListener('change', apply);
      return {p, ...entry};
    });
    const standard = checkbox('工作区工具仅通过 Code Mode 调用', agent.workspace_code_mode_only === true);
    standard.input.name = 'workspace_code_mode_only';
    standard.wrap.className = 'ws-mode';
    workspaceBox.append(standard.wrap);
    const byId = new Map(granted.map(s => [s.id,s]));
    const ordinary = section('普通服务');
    const managers = section('工作区管理权限');
    managers.append(node('p', 'ws-explain', '单独授权后，仍需在具体会话中勾选。'));
    const hostGrants = {...agent.grants?.service_hosts};
    let hostsChanged = false;
    function hostFilter(service, row) {
      const key = service.id;
      const available = new Set(service.hosts || []);
      const scoped = Array.isArray(hostGrants[key]);
      if (!available.size && !scoped) return;
      // An explicit list stays explicit even if it happens to include every
      // currently listed Host. Future Hosts are included only in "all" mode.
      const selected = new Set(scoped ? hostGrants[key] : available);
      const box = node('details', 'ws-host-filter');
      box.dataset.service = key;
      const summary = node('summary');
      const all = checkbox('所有主机（含以后新增的主机）', !scoped);
      all.input.disabled = !admin;
      const hosts = node('div', 'ws-host-options');
      box.append(summary, all.wrap, hosts);
      ordinary.append(box);
      function sync() {
        box.hidden = !row.allow.checked && !scoped;
        hosts.hidden = all.input.checked;
        const none = !all.input.checked && !selected.size;
        const label = all.input.checked ? '全部主机' : none ? '未允许任何主机' : [...selected].join('、');
        summary.textContent = '主机范围 · ' + label;
        if (none) {
          row.preset.checked = false;
          row.preset.disabled = true;
        } else row.sync();
      }
      function change() {
        hostsChanged = true;
        if (all.input.checked) delete hostGrants[key];
        else hostGrants[key] = [...selected];
        sync();
      }
      for (const id of new Set([...available, ...selected])) {
        const host = checkbox(id + (available.has(id) ? '' : '（未列出）'), selected.has(id));
        host.input.disabled = !admin;
        host.input.addEventListener('change', () => {
          if (host.input.checked) selected.add(id);
          else selected.delete(id);
          change();
        });
        hosts.append(host.wrap);
      }
      hosts.append(node('small', '', '只允许勾选的主机。全部取消后，此服务没有可用工具。'));
      all.input.addEventListener('change', change);
      row.allow.addEventListener('change', sync);
      sync();
    }
    const services = new Map(catalog.filter(s => s.source === 'oi' &&
      ['ordinary','manager','host-manager'].includes(s.kind)).map(s => [s.id, s]));
    for (const s of granted) if (!services.has(s.id)) services.set(s.id, s);
    for (const id of preferred.services) if (!services.has(id)) services.set(id, {id, ready:false});
    const devices = section('设备管理权限');
    devices.append(node('p', 'ws-explain', '逐项授权。安装应用通常需要 plan_install 和 install_app。授权后仍需在发起会话中勾选设备管理服务。'));
    const deviceRows = [];
    for (const service of services.values()) {
      if (service.kind !== 'host-manager') continue;
      const box = node('div', 'ws-host-options');
      devices.append(node('strong', '', serviceLabel(service)), box);
      if (!admin) {
        box.append(node('small', '', '可用操作由管理员指定'));
        continue;
      }
      const whole = agent.grants?.toolsets?.includes(service.id);
      const wholeBinding = agent.tools?.some(b => b.toolset === service.id);
      const members = (service.members || []).map(key => {
        const initial = !!((whole || agent.grants?.tools?.includes(key)) &&
          (wholeBinding || agent.tools?.some(b => (b.tool || b) === key)));
        const row = checkbox(key.slice(service.id.length + 1), initial);
        row.input.disabled = service.ready === false && !initial;
        box.append(row.wrap);
        return {initial, key, input:row.input};
      });
      if (whole) box.append(node('small', '', '已授权整个管理服务。修改后只保留勾选的操作。'));
      deviceRows.push({service, members});
    }
    const serviceRows = [...services.values()].filter(s => s.kind !== 'host-manager').map(s => {
      const manager = s.kind === 'manager';
      const bound = (agent.tools || []).some(b => b?.toolset === s.id) && agent.grants?.toolsets?.includes(s.id);
      const wasAllowed = byId.has(s.id) || !!bound;
      const partial = !bound && byId.has(s.id);
      const individual = (agent.tools || []).some(b => s.members?.includes(b?.tool || b));
      const note = s.kind === 'device-app' ? '已通过「我的设备」授权，可在此调整新会话的默认选择' :
        partial ? '部分工具已单独授权，请在「工具管理」中调整' :
        individual ? '另有单独绑定的工具，取消整组授权后可能仍可用' : '';
      const row = permission(manager ? managers : ordinary, serviceLabel(s), [serviceNote(s), note].filter(Boolean).join(' · '), wasAllowed,
        !manager && preferred.services.includes(s.id), s.ready !== false, !manager);
      if (s.members?.length || s.hosts?.length) {
        const details = node('details', 'ws-service-members');
        const counts = [s.members?.length && (s.members.length + ' 个工具'), s.hosts?.length && (s.hosts.length + ' 台主机')];
        details.append(node('summary', '', counts.filter(Boolean).join(' · ')));
        if (s.hosts?.length) details.append(node('small', '', s.hosts.join('、')));
        if (s.members?.length) details.append(node('small', '', s.members.map(key =>
          key.startsWith(s.id + '.') ? key.slice(s.id.length + 1) : key).join('、')));
        row.copy.append(details);
      }
      // Whole-service access must not be inferred from a single-member grant.
      if (partial || s.kind === 'device-app') row.allow.disabled = true;
      if (!manager && s.kind !== 'device-app') hostFilter(s, row);
      return {id:s.id, wasAllowed, manager, ...row};
    });
    if (!ordinary.querySelector('input')) ordinary.append(node('p', 'ws-explain', '暂无可用的普通服务。'));
    root.append(ordinary);
    if (managers.querySelector('input')) root.append(managers);
    if (devices.querySelector('strong')) root.append(devices);
    root.append(node('p', 'ws-explain', '已有会话保留各自的选择。撤销授权后，后续调用会立即受限。'));
    return {element:root, read() {
      const patch = {
        default_workspaces:projectRows.filter(r => r.preset.checked).map(r => projectRef(r.p)),
        default_services:serviceRows.filter(r => !r.manager && r.preset.checked).map(r => r.id),
        workspace_code_mode_only:standard.input.checked,
      };
      if (admin) {
        patch.workspace_policy = policy.value;
        patch.allowed_workspaces = policy.value === 'selected' ?
          projectRows.filter(r => r.allow.checked).map(r => projectRef(r.p)) : [];
        const changes = serviceRows.filter(r => r.wasAllowed !== r.allow.checked);
        if (changes.length) {
          const added = changes.filter(r => r.allow.checked).map(r => r.id);
          const removed = new Set(changes.filter(r => !r.allow.checked).map(r => r.id));
          patch.tools = (agent.tools || []).flatMap(binding => {
            if (!removed.has(binding.toolset)) return [binding];
            if (!binding.tool) return [];
            const remaining = {...binding};
            delete remaining.toolset;
            return [remaining];
          });
          for (const id of added)
            if (!patch.tools.some(b => b.toolset === id)) patch.tools.push({toolset:id});
          const ids = new Set([...(agent.grants?.toolsets || []).filter(id => !removed.has(id)), ...added]);
          patch.grants = {...agent.grants, toolsets:[...ids]};
        }
        if (hostsChanged) patch.grants = {...(patch.grants || agent.grants), service_hosts:hostGrants};
        for (const {service, members} of deviceRows) {
          if (!members.some(m => m.initial !== m.input.checked)) continue;
          const changed = new Set(members.map(m => m.key));
          const enabled = members.filter(m => m.input.checked).map(m => m.key);
          const grants = patch.grants || agent.grants || {};
          patch.grants = {...grants,
            toolsets:(grants.toolsets || []).filter(key => key !== service.id),
            tools:[...(grants.tools || []).filter(key => !changed.has(key)), ...enabled],
          };
          patch.tools = (patch.tools || agent.tools || []).filter(b =>
            b.toolset !== service.id && !changed.has(b.tool || b));
          patch.tools.push(...enabled.map(tool => ({tool})));
        }
      }
      return patch;
    }};
  }

  function attachDesk({client, activeRead, open, button, edit, field, link, controls, data, getActor, requestFor, rev}) {
    const eid = encodeURIComponent;
    async function access(agent, read) {
      const actor = getActor(), path = 'agents/' + eid(agent.id);
      const [projects, sets, services] = await Promise.all([
        read(path + '/workspaces' + (actor.admin ? '?all=true' : '')),
        actor.admin ? read('catalog/toolsets') : [],
        read(path + '/oi-services'),
      ]);
      const control = accessControl(agent, projects, sets, services, actor.admin);
      // Rendering legacy defaults is not an edit. Do not materialize inherited
      // selections or change their representation on an unrelated save.
      const initial = control.read();
      return {element:control.element, apply(patch) {
        const values = control.read();
        for (const [key, value] of Object.entries(values))
          if (JSON.stringify(value) !== JSON.stringify(initial[key])) patch[key] = value;
        // Legacy agents default to all granted services. Granting access alone
        // must not silently select the newly available service in future chats.
        if (values.tools && agent.default_services == null) patch.default_services = values.default_services;
      }};
    }

    const actionPath = (host, action) => 'workspace-managers/' + eid(host.instance) + '/' +
      eid(host.service) + '/' + action;
    const can = (host, action) => !!host.service && host.ready && host.actions?.includes(action);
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
        '将撤下执行服务并释放项目实例，文件会保留。同名重建无法恢复这些会话的绑定。' :
        '将停止这个项目的实例，保留工作区定义和文件。';
      edit(title, [field('name', '工作区', host.host + ' / ' + (p.name || p.workspace_id), 'text',
        {disabled:true, hint:message + (related.length ? ' 涉及当前账号的会话 ' + related.join('、') : '')})],
        () => send({workspace_id:p.workspace_id}), title);
    }

    const statusNames = {ready:'已就绪',partial:'部分可用',stopped:'已停止',failed:'启动失败',empty:'未选择 App',
      starting:'启动中',stopping:'停止中',offline:'离线',pending:'准备中',unavailable:'执行入口不可用'};
    function projectCard(host, p) {
      const card = node('article', 'oi-service ws-card');
      card.dataset.workspace = p.workspace_id || p.workspace_ref;
      const top = node('div', 'oi-service-head');
      const title = node('div');
      title.append(node('h4', '', p.name || p.workspace_ref || p.workspace_id),
        node('small', '', [p.target || p.alias, p.environment, p.directory].filter(Boolean).join(' · ')));
      // A host without a management Service can still execute a project. Only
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
        node('small', '', '执行 Service  ' + (p.service || '暂无可用入口')));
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
        node('p', '', [host.instance, host.service || '仅执行'].join(' · ')));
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
              ready:p?.ready, service:p?.service, admitted:p?.admitted,
              actions:p?.actions, sessions:p?.sessions || row.sessions, workspace_ref:p?.workspace_ref});
          }
        } catch (e) {
          view.append(node('p', 'oi-notice', '读取管理目录失败。' + e.message));
        }
      }
      const cards = node('div', 'oi-services');
      for (const p of projects.values()) cards.append(projectCard(host, p));
      if (!cards.childElementCount && !view.querySelector('.oi-notice'))
        cards.append(node('p', 'desk-empty', '此主机还没有工作区。'));
      view.append(cards);
      return view;
    }

    function deviceInvitation(agentId, pageSignal, refreshHosts) {
      const card = node('section', 'oi-service device-join');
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
  return {projectKey, projectLabel, toolLabel, selected, defaults, changes, equal, indexCatalog, choices, attachDesk};
})();
