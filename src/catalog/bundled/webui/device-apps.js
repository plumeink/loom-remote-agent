/* OI's device catalog is queried only when an administrator opens one of these pages.
 * Device delegation is a ceiling. Only an explicit operator edit can grant Agent installs. */
'use strict';
window.createLoomDeviceApps = function createLoomDeviceApps({
  client, node, button, open, link, edit, field, controls, facts, editor, getActor,
}) {
  const choices = new WeakMap();
  const icons = {
    device:'M4 4h16q2 0 2 2v10H2V6q0-2 2-2ZM8 20h8m-4-4v4',
    app:'M12 2 3 7v10l9 5 9-5V7ZM3 7l9 5 9-5m-9 5v10M7.5 4.5l9 5',
    bundle:'M12 2 2 7l10 5 10-5ZM2 12l10 5 10-5M2 17l10 5 10-5',
    'code-mode':'m7 6-5 6 5 6m10-12 5 6-5 6M14 3l-4 18',
    folder:'M2 7V5q0-1 2-1h5l3 3h8q2 0 2 2v9q0 2-2 2H4q-2 0-2-2ZM3 10h18',
    browser:'M4 3h16q2 0 2 2v14q0 2-2 2H4q-2 0-2-2V5q0-2 2-2ZM2 9h20M6 6h.1M9 6h.1M12 6h.1',
    shell:'M3 5l7 7-7 7m10 0h8',
    storage:'M3 6a9 3.5 0 0 0 18 0 9 3.5 0 0 0-18 0Zm0 0v12a9 3.5 0 0 0 18 0V6M3 12a9 3.5 0 0 0 18 0',
    search:'M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0Zm-2 6 6 6',
  };
  const tileIcon = new Map([
    ['code-mode','code-mode'], ['workspace','folder'], ['filesystem','folder'], ['shell','shell'],
    ['sql-use','storage'], ['registry','storage'], ['memory-use','storage'], ['browser','browser'],
    ['computer-use','device'], ['file-store','storage'],
  ]);
  // Localized search hints for the bundled catalog. Always keep the Registry
  // publisher, package identifier and the selected release visible separately.
  const hints = new Map([
    ['bundle:workspace','一次装好工作区和配套应用，默认只读。'],
    ['bundle:loom-oi-server-kit','一起安装桌面、容器、绘图和文件工具。'],
    ['workspace','管理设备上的工作区。首次接入可选工作区 Bundle。'],
    ['code-mode','执行 Lua 程序，组合已授权的工具。'],
    ['filesystem','浏览和编辑授权目录中的文件。'],
    ['shell','在设备上运行 Bash 或 PowerShell 命令。'],
    ['skills','查找并阅读设备上的 Skill。'],
    ['browser','启动独立的 Chromium 浏览器会话。'],
    ['computer-use','查看桌面画面，按授权操作键盘和鼠标。'],
    ['registry','查询应用、Bundle 和可安装的版本。'],
    ['file-store','上传文件，浏览存储目录并获取文件引用。'],
    ['loom-oi','查看可访问的主机、应用和操作。'],
    ['obsidian','搜索、阅读和编写 Obsidian 笔记。'],
    ['sql-use','在独立的 SQLite 数据库中执行查询。'],
    ['rule-engine','管理事件订阅、规则版本和执行状态。'],
    ['one-attention','将聊天消息交给 One，查看处理状态。'],
    ['media-use','处理图片、视频和音频，提取文字和声音。'],
    ['model-use','调用模型，提取字段或生成向量。'],
    ['scene-use','连接场景服务，查看和编辑三维场景。'],
    ['memory-use','记录经历，查询和整理记忆。'],
    ['loom-chat','连接 Chat，收发消息并管理会话。'],
    ['loom-devops','连接 DevOps，部署服务并查看运行状态。'],
    ['loom-one-evals','提交 One 评测任务并查看结果。'],
    ['diagram-use','渲染图表，需要配置 Docker 运行环境。'],
    ['diagram-composer','根据主题和参考资料编排图表。'],
    ['magpie-use','管理模型供应商、额度和路由。'],
    ['docker-use','通过 Docker 管理主机上的容器。'],
    ['dockerctl','查看容器日志，启动、停止或重启容器。'],
    ['file-kit','处理交换区中的文件。'],
    ['file-manager','管理项目目录中的文件。'],
  ]);
  function describe(row) {
    return row.description || hints.get(packageName(row)) ||
      (row.kind === 'bundle' ? '预览组合包含的应用后再安装。' : '预览此应用提供的操作后再安装。');
  }
  function icon(type) {
    const box = node('span','da-icon da-' + type);
    box.setAttribute('aria-hidden','true');
    const svg = document.createElementNS('http://www.w3.org/2000/svg','svg');
    svg.setAttribute('viewBox','0 0 24 24');
    const path = document.createElementNS(svg.namespaceURI,'path');
    path.setAttribute('d',icons[type]);
    svg.append(path);
    box.append(svg);
    return box;
  }
  function select(label) {
    const input = node('select');
    input.setAttribute('aria-label',label);
    return input;
  }
  function labeled(title, input) {
    const label = node('label','da-field');
    label.append(node('span','',title),input);
    return label;
  }
  const id = encodeURIComponent;
  const packageName = row => row.kind === 'bundle' ? 'bundle:' + row.name : row.name;
  const display = pkg => pkg.startsWith('bundle:') ? pkg.slice(7) + ' · Bundle' : pkg;
  const labelOf = device => device.name || device.host || device.channel;
  const numeric = value => /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(value);
  const versions = new Intl.Collator('en', { numeric:true });
  const compare = (a,b) => Number(numeric(b.version)) - Number(numeric(a.version)) ||
    versions.compare(b.version, a.version);
  function size(bytes) {
    if (!(bytes > 0)) return '';
    if (bytes < 1024) return bytes + ' B';
    return bytes < 1048576 ? Math.ceil(bytes / 1024) + ' KB' : (bytes / 1048576).toFixed(1) + ' MB';
  }
  function readable(error) {
    const msg = error.message || String(error);
    if (/requires local approval|delegated scope changed/i.test(msg))
      return '需要在设备本机确认权限变更。' + msg;
    if (/not managed by|another owner/i.test(msg))
      return '该项由其他连接或设备本机管理，请在设备上核对委托范围。';
    if (/still referenced|in use|release owned instances/i.test(msg))
      return '请先处理依赖此应用的实例或 Bundle。' + msg;
    return msg;
  }

  async function releases(call, host) {
    const result = new Map(), visited = new Set();
    let cursor;
    do {
      if (visited.has(cursor) || visited.size >= 100) throw Error('应用目录分页异常，请刷新后重试。');
      visited.add(cursor);
      const page = await call('search_packages', {keyword:'',limit:100,cursor});
      for (const row of page.items) {
        if (row.platform !== host.platform || row.arch !== host.arch || row.deprecated ||
            !['app','bundle'].includes(row.kind) || !row.name || !row.publisher || !row.version ||
            !/^[a-f0-9]{64}$/i.test(row.sha256)) continue;
        const source = [row.kind,row.publisher,row.name].join('/');
        if (!result.has(source)) result.set(source, []);
        result.get(source).push({...row,source});
      }
      cursor = page.next_cursor;
    } while (cursor);
    return Array.from(result.values(), candidates => candidates.sort(compare));
  }

  function accessPanel(device, refresh) {
    const panel = node('section','da-access');
    const text = node('div');
    text.append(node('strong','',device.managed ? '调整应用管理范围' : '在这台设备上允许应用管理'),
      node('p','','请在目标设备上核对发布者和允许管理的应用，确认后重新检查。管理权限仅供管理员在这里使用，不会自动授予 Agent。'));
    if (device.enable_command) {
      const command = node('textarea');
      command.value = device.enable_command;
      command.readOnly = true;
      command.spellcheck = false;
      command.setAttribute('aria-label','本机授权命令');
      const copy = button('复制 PowerShell 命令',async () => {
        try {
          await navigator.clipboard.writeText(command.value);
          copy.textContent = '已复制，请在目标设备上运行';
        } catch {
          command.focus(); command.select();
          copy.textContent = '命令已选中，请手动复制';
        }
      });
      text.append(command,controls(copy,button('重新检查', refresh)));
    } else {
      text.append(node('code','','oic --config <配置路径> app-management enable --connection default --publisher <发布者>'),
        button('重新检查', refresh));
    }
    text.append(node('p','','若要管理本机已安装的应用，请填写要委托的完整列表，例如 bundle:workspace,code-mode。'),
      node('p','', device.enable_command ?
        '如需安装新的工作区 Bundle，请按命令提示确认允许的只读目录。' :
        '如需安装新的工作区 Bundle，请在本机用 --workspace-root 指定允许的只读目录。'));
    panel.append(icon('device'),text);
    if (!device.managed) return panel;
    const more = node('details','da-grant');
    more.append(node('summary','','本机授权设置'),panel);
    return more;
  }

  function agentInstallPanel(agentId, device, catalog, signal, currentView) {
    const path = 'agents/' + id(agentId);
    const panel = node('details','da-grant da-install');
    const summary = node('summary','','允许 Agent 安装应用');
    const status = node('div','da-note');
    status.setAttribute('role','status');
    const form = node('fieldset','da-access');
    form.hidden = true;
    panel.append(summary,form,status);
    // OIC marks approved publishers in this device's catalog. Never infer a
    // publisher from the device label, current connection or installed apps.
    const publishers = new Set(catalog.map(group => group[0])
      .filter(row => row.kind === 'app' && row.publisher_allowed === true).map(row => row.publisher));
    function report(message, error = false) {
      status.textContent = message;
      status.classList.toggle('error',error);
    }
    function render(agent) {
      if (agent.id !== agentId || !agent.revision) throw Error('请刷新后核对 Agent 和当前修订。');
      const grants = agent.grants || {};
      const devices = {__proto__:null,...grants.device_apps};
      const grant = devices[device.channel];
      summary.textContent = '允许 Agent 安装应用 · ' + (grant ? '已开启' : '未开启');
      const toggle = node('label','da-run');
      const enabled = node('input');
      enabled.type = 'checkbox';
      enabled.checked = !!grant;
      enabled.disabled = !grant && !publishers.size;
      toggle.append(enabled,node('strong','','允许 Agent 安装应用'));
      const publisher = select('发布者');
      for (const name of publishers) publisher.add(new Option(name,name,false,name === grant?.publisher));
      if (grant && !publishers.has(grant.publisher)) {
        const previous = new Option(grant.publisher + '（当前不可用）',grant.publisher,false,true);
        previous.disabled = true;
        publisher.add(previous);
      }
      const packages = node('input');
      packages.spellcheck = false;
      packages.disabled = publisher.disabled = !publishers.size;
      packages.value = grant ? grant.packages.join(', ') : '';
      packages.placeholder = '留空时每次安装都要管理员批准';
      publisher.onchange = () => { packages.value = ''; };
      const fields = node('div','da-install-fields');
      fields.append(labeled('发布者',publisher),labeled('免确认应用包名',packages));
      const body = node('div');
      body.append(toggle,node('p','', '仅允许「' + (agent.name || agent.id) + '」在「' + labelOf(device) +
        '」查找和安装所选发布者的应用。不能升级或卸载，也不会扩大本机授权。'));
      if (!publishers.size) body.append(node('p','','请检查设备连接和本机授权。当前仅可撤销已有授权。'));
      const help = node('p','','用英文逗号分隔包名，不填发布者前缀。该发布者的其他应用需管理员批准，留空则每次都要批准。');
      const save = button('保存授权',async () => {
        if (!currentView()) return;
        const next = {__proto__:null,...devices};
        if (enabled.checked) {
          if (!publishers.has(publisher.value)) return report('请选择已获本机授权的发布者。',true);
          const names = packages.value.trim() ? packages.value.split(',').map(s => s.trim()) : [];
          if (names.some(name => !/^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/.test(name)))
            return report('请用英文逗号分隔单个应用包名，不支持发布者前缀、Bundle 或通配符。',true);
          if (names.some(name => /^oic$/i.test(name))) return report('不能授权安装设备管理程序。',true);
          next[device.channel] = {publisher:publisher.value,packages:[...new Set(names)]};
        } else delete next[device.channel];
        form.disabled = true;
        report('正在保存…');
        try {
          const saved = await client.request(path,{method:'PATCH',signal,
            body:{expected_revision:agent.revision,grants:{...grants,device_apps:next}}});
          if (!currentView()) return;
          render(saved);
          report(enabled.checked ? '已保存安装授权。' : '已撤销此设备的安装授权。');
          await client.reloadAgents(saved);
        } catch (e) {
          if (currentView()) report('请重新读取授权后核对。' + readable(e),true);
        } finally { form.disabled = false; }
      },'desk-button primary');
      enabled.onchange = () => {
        fields.hidden = help.hidden = !enabled.checked;
        save.hidden = enabled.checked ? !publishers.size : !grant;
        save.textContent = enabled.checked ? '保存授权' : '撤销授权';
        report('');
      };
      enabled.onchange();
      body.append(fields,help,controls(save,button('重新读取授权',load)));
      form.replaceChildren(body);
      form.hidden = false;
    }
    async function load() {
      if (!currentView()) return;
      form.disabled = true;
      report('正在读取授权…');
      try {
        const agent = await client.request(path,{signal});
        if (currentView()) render(agent);
      } catch (e) {
        if (currentView()) {
          report('读取授权失败。' + readable(e),true);
          status.append(button('重试',load));
        }
      } finally { form.disabled = false; }
    }
    panel.ontoggle = () => {
      if (panel.open && form.hidden && !form.disabled) load();
    };
    return panel;
  }

  function view(discover) {
    return async (_, refreshing, {agentId, signal}) => {
      const actor = getActor();
      const available = client.listAgents().filter(a => client.canChat(a.id));
      if (!available.length) return [controls(node('p','desk-empty','先创建一个可接入设备的 Agent。'), link('前往 Agent','agents'))];
      const state = choices.get(actor) || {};
      choices.set(actor,state);
      const agent = select('Agent');
      for (const a of available) agent.add(new Option(a.name || a.id,a.id,false,a.id === (agentId || state.agent || client.currentAgent())));
      const host = select('目标设备');
      host.disabled = true;
      const toolbar = node('div','da-toolbar');
      const agents = labeled('Agent',agent);
      const devices = labeled('目标设备',host);
      devices.prepend(icon('device'));
      const add = button('添加设备', () => open('workspaces',undefined,{agentId:agent.value}));
      toolbar.append(agents,devices,controls(add,discover ? link('我的设备','devices') : link('发现应用','discover')));
      const status = node('div','da-note');
      status.setAttribute('role','status');
      const area = node('div','da-area');
      const root = node('section','da-panel');
      root.append(toolbar,status,area);
      const target = () => 'agents/' + id(agent.value) + '/device-apps';
      let query, rows = [];
      const reset = () => {
        query?.abort();
        query = new AbortController();
        const current = AbortSignal.any([signal,query.signal]);
        area.replaceChildren();
        status.classList.remove('error');
        status.classList.add('loading');
        status.textContent = '正在读取设备…';
        return current;
      };
      const notify = (message,error = false,loading = false) => {
        status.classList.toggle('loading',loading);
        status.classList.toggle('error',error);
        status.textContent = message;
      };
      async function loadHosts() {
        const current = reset();
        state.agent = agent.value;
        host.disabled = true;
        host.replaceChildren();
        try {
          const response = await client.request(target(), {signal:current});
          if (current.aborted) return;
          rows = response.items;
          if (!rows.length) {
            notify('');
            area.append(blank('还没有接入的设备','可以添加新设备，或选择已关联设备的 Agent。',link('设备与工作区','workspaces')));
            return;
          }
          const selected = rows.find(d => d.channel === state.channel)
            || rows.find(d => d.online && d.managed) || rows.find(d => d.online) || rows[0];
          for (const d of rows) {
            const repeated = rows.some(other => other !== d && labelOf(other) === labelOf(d));
            const name = [labelOf(d),repeated && d.channel,!d.online && '离线'].filter(Boolean).join(' · ');
            host.add(new Option(name,d.channel,false,d === selected));
          }
          host.disabled = false;
          await loadDevice();
        } catch (e) {
          if (!current.aborted) {
            notify('读取设备失败。' + readable(e),true);
            area.append(button('重试',loadHosts));
          }
        }
      }
      async function loadDevice(result = '') {
        const current = reset();
        const device = rows.find(row => row.channel === host.value);
        if (!device) return;
        state.channel = device.channel;
        const actions = new Set(device.actions || []);
        const base = target() + '/' + id(device.channel) + '/';
        const currentView = () => !current.aborted && getActor() === actor;
        const call = async (action,body = {}) => {
          if (!currentView() || !actions.has(action)) throw Error('设备或权限已变化，请刷新后重试。');
          return client.request(base + action, {signal:current,method:'POST',body});
        };
        const title = labelOf(device);
        const meta = node('div','da-meta');
        const online = node('span','da-status' + (device.online ? ' ok' : ''), device.online ? '在线' : '离线');
        meta.append(online,node('span','',device.host || device.channel));
        area.append(meta);
        const showGrant = (catalog = []) => {
          if (discover || !actor.admin) return;
          // A disconnected Host no longer reports delegation. Keep revocation available.
          const listed = client.listAgents().find(a => a.id === agent.value);
          const delegated = device.online && device.managed && device.host === device.channel &&
            ['search_packages','plan_install','install_app'].every(action => actions.has(action));
          if (delegated || Object.hasOwn(listed?.grants?.device_apps || {},device.channel))
            area.append(agentInstallPanel(agent.value,device,delegated ? catalog : [],current,currentView));
        };
        if (!device.online || !device.managed) {
          notify('');
          showGrant();
          area.append(!device.online ? blank('设备离线','请在 ' + title + ' 上启动 OIC，然后重新检查。',button('重新检查',loadHosts)) :
            accessPanel(device,loadHosts));
          return;
        }
        if (!discover) area.append(accessPanel(device,loadHosts));
        notify(result || '正在读取设备应用和可用版本…', false, !result);
        try {
          const info = device.platform && device.arch ? device : await call('get_host');
          if (!currentView()) return;
          if (!info.platform || !info.arch) throw Error('缺少目标设备的平台信息。');
          meta.append(node('span','',info.platform + ' / ' + info.arch));
          const [catalog, packages, instances] = await Promise.allSettled([
            releases(call,info),
            call('list_apps'),
            actions.has('list_instances') ? call('list_instances') : {instances:[]},
          ]);
          if (!currentView()) return;
          showGrant(catalog.value);
          if (discover && catalog.status === 'rejected') throw catalog.reason;
          if (!discover && packages.status === 'rejected') throw packages.reason;
          const errors = [catalog,packages,instances].filter(e => e.status === 'rejected');
          notify([result,...errors.map(e => readable(e.reason))].filter(Boolean).join(' '), !!errors.length);
          const installed = new Map([...(packages.value?.apps || []),...(packages.value?.bundles || [])].map(p => [p.name,p]));
          const context = {discover,title,device,actions,info,call,currentView,loadDevice,installed,agentName:agent.selectedOptions[0].text,
            catalog:catalog.value || [],instances:instances.value?.instances || [],hasInventory:packages.status === 'fulfilled'};
          area.append(directory(context));
        } catch (e) {
          if (!currentView()) return;
          if (!area.querySelector('.da-install')) showGrant();
          notify([result,'读取应用失败。' + readable(e)].filter(Boolean).join(' '),true);
          area.append(button('重新检查', loadHosts));
        }
      }
      agent.onchange = () => {state.channel = '';loadHosts();};
      host.onchange = () => loadDevice();
      signal.addEventListener('abort', () => {
        if (editor.open && editor.querySelector('.da-review')) editor.close();
      }, {once:true});
      const loading = loadHosts();
      if (refreshing) await loading;
      return [root];
    };
  }

  function blank(title, text, action) {
    const empty = node('div','da-empty');
    empty.append(icon('app'),node('strong','',title),node('p','',text));
    if (action) empty.append(action);
    return empty;
  }

  function directory(context) {
    const {discover,catalog,installed,instances} = context;
    // A bundle and an app may share a name. Resolve updates from the original
    // publisher only, and only compare numeric versions as OIC does.
    const match = (pkg, group) => (!pkg.registry?.publisher || pkg.registry.publisher === group[0].publisher) &&
      packageName(group[0]) === pkg.name;
    const choices = discover ? catalog : Array.from(installed.values(),pkg => {
      const groups = catalog.filter(group => match(pkg,group));
      return groups.length === 1 ? groups[0] : [{name:pkg.name.replace(/^bundle:/,''),
        kind:pkg.name.startsWith('bundle:') ? 'bundle' : 'app', publisher:pkg.registry?.publisher}];
    });
    const entries = choices.map(group => {
      const [row] = group;
      const key = packageName(row);
      const pkg = installed.get(key);
      // A retained child belongs to the original Bundle release. Its
      // standalone catalog entry is not a valid source for an upgrade.
      const childPackage = row.kind === 'app' && pkg?.registry?.kind === 'bundle';
      const newer = !!(pkg && !childPackage && match(pkg,group) &&
        catalog.filter(g => match(pkg,g)).length === 1 && numeric(pkg.version) &&
        numeric(row.version) && versions.compare(row.version,pkg.version) > 0);
      const update = newer && pkg.manageable && context.actions.has('upgrade_app');
      const children = instances.filter(i => row.kind === 'bundle' ? i.bundle === row.name : i.package === key);
      return {group,row,key,pkg,newer,update,children};
    });
    entries.sort((a,b) => Number(b.update) - Number(a.update) ||
      Number(b.row.kind === 'bundle') - Number(a.row.kind === 'bundle') || a.key.localeCompare(b.key));
    if (!entries.length) return discover ?
      blank('暂无适配的应用','请检查设备平台、应用来源和设备访问范围。',link('OI 连接与授权','oi')) :
      blank('还没有安装应用','在「发现应用」查看适用于这台设备的应用和 Bundle。', link('去发现应用','discover'));
    const section = node('div','da-directory');
    const bar = node('div','da-filters');
    const tabs = node('div','da-switch');
    tabs.setAttribute('role','group');
    tabs.setAttribute('aria-label','筛选类型');
    const search = node('input');
    search.type = 'search';
    search.placeholder = '搜索应用、Bundle 或发布者';
    search.setAttribute('aria-label',search.placeholder);
    const searchBox = node('label','da-search');
    searchBox.append(icon('search'),search);
    const list = node('div',discover ? 'da-grid' : 'da-list');
    const summary = node('span','visually-hidden');
    summary.setAttribute('role','status');
    let category = 'all';
    function filter() {
      const query = search.value.toLowerCase().trim();
      for (const tab of tabs.children) tab.setAttribute('aria-pressed', String(tab.dataset.type === category));
      const shown = entries.filter(({row,update,key,children}) => {
        if (category !== 'all' && !(category === 'update' ? update : category === row.kind)) return false;
        return [key,row.publisher,describe(row),row.kind === 'bundle' ? '套装' : '应用',...children.map(i=>i.name)]
          .filter(Boolean).join(' ').toLowerCase().includes(query);
      });
      list.replaceChildren(...shown.map(item => card(context,item)));
      summary.textContent = shown.length + ' 项';
      if (!shown.length) list.append(blank('没有匹配结果','可以换一个关键词，或查看全部应用。',button('查看全部',() => {
        search.value = ''; category = 'all'; filter(); search.focus();
      })));
    }
    for (const [type,name] of [['all','全部'],['app','OIApp'],['bundle','Bundle'],['update','可升级']]) {
      const count = entries.filter(e => type === 'all' || (type === 'update' ? e.update : e.row.kind === type)).length;
      if (type === 'update' && !count) continue;
      const tab = button(name,() => {category = type; filter();},'da-tab');
      tab.dataset.type = type;
      tab.append(node('span','',count));
      tabs.append(tab);
    }
    search.oninput = filter;
    bar.append(tabs,searchBox);
    filter();
    section.append(bar,summary,list);
    return section;
  }

  function card(context, item) {
    const {discover,actions,hasInventory} = context;
    const {group,row,key,pkg,newer,update,children} = item;
    const bundle = row.kind === 'bundle';
    const tile = node('article','da-card');
    tile.dataset.package = key;
    tile.setAttribute('aria-label',display(key));
    const head = node('div','da-item-head');
    const identity = node('div','da-identity');
    identity.append(node('h3','',row.name),
      node('span','da-caption',[bundle ? 'Bundle' : 'OIApp',row.publisher || '本机安装'].join(' · ')));
    head.append(icon(bundle ? 'bundle' : tileIcon.get(row.name) || 'app'), identity);
    const body = node('div','da-version');
    const buttons = controls();
    const conflict = pkg?.registry?.publisher && row.publisher !== pkg.registry.publisher;
    const disabled = pkg && !pkg.manageable;
    const action = (label,fn,style = '') => button(label,fn,'desk-button ' + style);
    if (!pkg && row.publisher_allowed !== true) {
      body.append(node('span','',row.version));
      buttons.append(node('span','da-caption','发布者未获本机授权'));
    } else if (conflict) {
      body.append(node('span','','其他发布者已使用此包名'));
      buttons.append(link('查看','devices'));
    } else if (pkg) {
      body.append(node('span','',pkg.version || '未标注版本'));
      if (newer) body.append(node('span','da-update','→ ' + row.version));
      if (discover) {
        if (!update)
          buttons.append(button('已安装', () => open('devices'), 'desk-link'));
      } else {
        if (bundle && pkg.packages?.length) body.append(node('span','da-caption',pkg.packages.length + ' 个应用'));
        if (disabled) buttons.append(node('span','da-caption','仅查看'));
        else if (actions.has('uninstall_app')) buttons.append(action('卸载', () => uninstall(context,pkg,children), 'da-danger'));
      }
      if (update) buttons.append(action('升级',() => review(context,row,pkg),'primary'));
    } else {
      const labels = version => [version.version,size(version.size_bytes)].filter(Boolean).join(' · ');
      let chosen = row;
      if (group.length > 1) {
        const version = select(display(key) + ' 版本');
        for (const release of group) version.add(new Option(labels(release),release.version));
        version.onchange = () => { chosen = group[version.selectedIndex]; };
        body.append(version);
      } else body.append(node('span','',labels(row)));
      if (hasInventory && actions.has('plan_install') && actions.has('install_app')) {
        buttons.append(action('安装', () => {
          if (bundle && chosen.name === 'workspace') workspace(context, chosen);
          else review(context,chosen);
        },'primary'));
      } else buttons.append(node('span','da-caption','仅查看'));
    }
    const rowDetails = node('div','da-overview');
    rowDetails.append(head);
    if (discover) rowDetails.append(node('p','da-description',describe(row)));
    rowDetails.append(body,buttons);
    tile.append(rowDetails);
    if (!discover) {
      if (bundle && pkg.packages?.length) {
        tile.append(node('div','da-member','包含 ' + pkg.packages.join('、')));
      }
      if (children.length) {
        const summary = node('details','da-instances');
        const toggle = node('summary');
        const running = children.filter(i => i.ready).length;
        toggle.append(node('span','da-status' + (running ? ' ok' : ''),running + ' / ' + children.length + ' 个实例就绪'),
          node('span','da-caption','查看实例'));
        summary.append(toggle,...children.map(i => instance(context,i)));
        tile.append(summary);
      }
    }
    return tile;
  }

  function instance(context,i) {
    const {actions} = context;
    const line = node('div','da-instance');
    const copy = node('div','da-identity');
    const status = i.ready ? '已就绪' : i.autostart ? '尚未就绪' : '已停止';
    copy.append(node('strong','',i.instance_id),
      node('span','da-caption',[status,i.registered && '已登记',(i.published || i.agent_available) && '已发布',i.agent_available && (context.agentName + ' 可用'),i.error].filter(Boolean).join(' · ')));
    const buttons = controls();
    const add = (action,label,impact) => {
      if (!i.manageable || !actions.has(action)) return;
      const removing = action === 'remove_instance';
      const body = {instance_id:i.instance_id};
      const details = [['实例',i.instance_id],['应用',i.package]];
      if (removing && i.owned_instances?.length) {
        if (!i.cleanup_revision) return;
        details.push(['一并移除的子实例',i.owned_instances.join('、')]);
        impact = '移除管理实例和以上 ' + i.owned_instances.length + ' 个子实例的配置，保留工作区目录、文件和应用包。';
        body.cleanup_revision = i.cleanup_revision;
      }
      details.push(['影响',impact]);
      buttons.append(button(label,() =>
        confirm(context,label + '实例',details,action,body,'实例 ' + i.instance_id + ' 已' + label),
        'desk-button' + (removing ? ' da-danger' : '')));
    };
    if (i.ready || i.autostart) add('stop_instance','停止','正在使用此实例的操作将中断。');
    else {
      add('start_instance','启动','使用设备上已有的设置启动此实例。');
      add('remove_instance','移除','移除此实例的配置，保留用户文件。');
    }
    if (!buttons.childElementCount) buttons.append(node('span','da-caption','仅查看'));
    line.append(copy,buttons);
    return line;
  }

  function workspace(context,row) {
    const directory = field('root','工作区目录','','text',{required:true,
      placeholder:context.info.platform === 'windows' ? 'E:\\MyWork' : '/home/me/project',
      hint:'填写设备上已经批准的绝对路径。仅开放文件读取，不启用终端。'});
    edit('安装工作区 Bundle',[
      reviewField('目标设备',facts(targetFacts(context))),directory,
      field('name','工作区名称',context.title,'text',{required:true}),
    ], ({root,name}) => {
      if (!name.trim() || !root.trim()) throw Error('请填写工作区名称和目录。');
      review(context,row,null,{root:root.trim(),name:name.trim(),apps:['filesystem'],read_only:true});
      return false;
    },'预览安装',context.currentView);
  }
  const reviewField = (title,element) => {
    element.classList.add('da-review');
    return field('receipt',title,{element,read:() => null},'custom');
  };
  const targetFacts = ctx => [['Agent',ctx.agentName],['设备',ctx.title],['通道',ctx.device.channel]];
  async function commit(context,action,body,message) {
    try {
      const result = await context.call(action,body);
      if (!context.currentView()) return;
      if (result.retained_packages?.length) message += '。保留 ' + result.retained_packages.join('、');
      if (result.refresh === 'ready') message += '。' + context.agentName + ' 已获授权，工具目录已刷新。已有会话保留原选择。';
      else if (result.refresh === 'pending') message += '。设备操作已完成，等待应用目录同步，请稍后刷新。';
      await context.loadDevice(message);
    } catch (error) {
      throw Error(readable(error));
    }
  }
  function confirm(context,title,items,action,body,message) {
    edit(title,[reviewField('确认操作范围',facts([...targetFacts(context),...items]))],
      () => commit(context,action,body,message),'确认' + title,context.currentView);
  }
  function uninstall(context,pkg,children) {
    const name = display(pkg.name);
    const bundle = pkg.name.startsWith('bundle:');
    const refs = [...context.installed.values()].filter(p => p.packages?.includes(pkg.name)).map(p => display(p.name));
    const instances = children.map(i => i.instance_id);
    const blocked = !!(refs.length || instances.length);
    const label = instances.length ? '请先展开此项的「查看实例」，停止并移除关联实例。' :
      refs.length ? '请先卸载仍在使用此应用的 Bundle。' :
      bundle ? '卸载 Bundle 会保留子包。' : '将从设备移除此应用包，保留用户文件。';
    edit('卸载 ' + name,[reviewField('确认卸载范围',facts([...targetFacts(context),
      ['版本',pkg.version],['影响',label],['关联实例',instances.join('、')],['关联 Bundle',refs.join('、')],
      ['保留应用',bundle ? pkg.packages?.join('、') : '']]))],
      () => commit(context,'uninstall_app',{name:pkg.name},name + ' 已卸载'),
      '确认卸载',() => context.currentView() && !blocked);
  }
  function review(context,row,pkg,inputs) {
    const key = packageName(row), description = display(key);
    const verb = pkg ? '升级' : '安装';
    const release = {version:row.version,sha256:row.sha256};
    const details = node('div','da-review-content');
    details.append(facts([...targetFacts(context),['发布者',row.publisher],
      ['版本',(pkg ? pkg.version + ' → ' : '') + row.version],
      ['工作区',inputs?.name],['只读目录',inputs?.root]]));
    const receipt = node('div','da-receipt');
    receipt.setAttribute('role','status');
    const run = node('input');
    run.type = 'checkbox';
    const grant = node('input');
    grant.type = 'checkbox';
    const consent = node('label','da-run');
    consent.hidden = true;
    consent.append(grant,node('span','','同时授权当前 Agent 使用下列操作'));
    if (!pkg && row.kind === 'app') {
      const label = node('label','da-run');
      label.append(run,node('span','','安装后启动实例'));
      details.append(label, consent, node('p','da-caption','实例启动后自动发布。授予使用权后，仍受 Agent 允许范围和会话选择限制。'));
    }
    details.append(receipt);
    let generation = 0, plan;
    const valid = () => !!plan && context.currentView();
    const save = edit(verb + ' ' + description,[reviewField('请核对设备和版本', details)],async () => {
      if (!valid()) throw Error('请重新读取操作计划。');
      run.disabled = grant.disabled = true;
      const payload = pkg ? {name:key,...release} : {plan_id:plan.plan_id};
      if (pkg && plan.requires_stop?.length) payload.restart = true;
      try {
        await commit(context,pkg ? 'upgrade_app' : 'install_app',payload,
          description + ' 已' + verb + ' · ' + row.version + (pkg || inputs || run.checked ? '' : ' · 未启动实例'));
      } finally {
        run.disabled = grant.disabled = false;
      }
    },'确认' + verb, valid);
    async function preview() {
      const rev = ++generation;
      const active = () => context.currentView() && save.isConnected && editor.open && rev === generation;
      plan = null;
      save.disabled = true;
      receipt.replaceChildren(node('p','da-loading','正在向设备核对安装包、权限和实例…'));
      const body = pkg ? {name:key,...release,dry_run:true} : {source:row.source,...release,inputs};
      if (run.checked) {
        body.instance = {name:row.name,config:{}};
        body.grant = grant.checked;
      }
      try {
        const result = await context.call(pkg ? 'upgrade_app' : 'plan_install',body);
        if (!active()) return;
        if (result.version !== row.version || result.sha256 !== row.sha256 ||
            !result.packages?.length || (!pkg && !result.plan_id))
          throw Error('计划与所选版本或摘要不一致，请刷新目录后重试。');
        receipt.replaceChildren();
        if (run.checked && !result.instances?.some(i=>i.exports?.instance_ref && i.exports.actions?.length))
          throw Error('设备未返回实例的操作范围，请刷新目录后重试。');
        const names = result.instances?.map(i => i.instance_id || i.name).filter(Boolean) || [];
        if (result.requires_stop?.length) receipt.append(node('p','da-restart',
          '升级会暂停并重启 ' + result.requires_stop.join('、') + '，正在执行的操作可能中断。'));
        else if (names.length) receipt.append(node('p','',(pkg ? '关联实例' : '创建实例') + ' · ' + names.join('、')));
        else if (!pkg) receipt.append(node('p','','仅安装应用包，不会启动实例。'));
        for (const i of result.instances || []) {
          if (!i.exports?.actions?.length) continue;
          const actions = node('details','da-package');
          actions.append(node('summary','',(i.name || i.exports.instance_ref) + ' · 发布 ' + i.exports.actions.length + ' 个操作'),
            node('p','',i.exports.actions.join('、')));
          receipt.append(actions);
        }
        for (const p of result.packages) {
          const line = node('details','da-package');
          const count = p.actions?.length || 0;
          line.append(node('summary','',p.name + ' · ' + p.version + ' · ' + count + ' 个操作'));
          if (count) line.append(node('p','',p.actions.join('、')));
          if (p.sha256) line.append(node('code','','SHA-256 ' + p.sha256));
          receipt.append(line);
        }
        const hash = node('details','da-package');
        hash.append(node('summary','','核对 SHA-256 摘要'), node('code','',row.sha256));
        receipt.append(hash);
        plan = result;
        save.disabled = !valid();
      } catch (error) {
        if (active()) receipt.replaceChildren(node('p','desk-form-error',readable(error)),button('重新预览',preview));
      }
    }
    run.onchange = () => {
      consent.hidden = !run.checked;
      if (!run.checked) grant.checked = false;
      preview();
    };
    grant.onchange = preview;
    preview();
  }
  return {discover:view(true), devices:view(false)};
};
