(() => {
  'use strict';

  const el = id => document.getElementById(id);
  const pathId = encodeURIComponent;
  const terminal = new Set(['completed', 'cancelled', 'failed']);
  const runLabels = {
    queued: '已排队，等待 Agent 接手…', running: 'Agent 正在处理…',
    waiting: '正在等待工具或外部结果…', waiting_delivery: '正在交付回复…',
  };
  const agentList = el('agent-list');
  const agentDialog = el('new-agent-dialog');
  const agentForm = el('new-agent-form');
  const agentNameInput = el('new-agent-name');
  const {portraitFor, setAvatar, agentAvatar, avatarOptions} = window.LoomAppearance;
  const sessionList = el('session-list');
  const resources = window.LoomWorkspaces;
  const projectPicker = el('workspace-select');
  const sessionDialog = el('new-session-dialog');
  const sessionProject = el('new-session-workspace');
  const prompt = el('prompt');
  const dialog = el('credential-dialog');
  const remember = el('remember-device');
  const logins = window.BroadcastChannel ? new BroadcastChannel('loom-webui-login') : null;
  if (!window.isSecureContext) {
    remember.checked = false;
    remember.disabled = true;
    remember.nextElementSibling.textContent = '使用 HTTPS 后可保持登录';
  }
  const messages = el('messages');
  const scroll = el('conversation-scroll');
  const mobile = matchMedia('(max-width: 720px)');
  const motion = matchMedia('(prefers-reduced-motion: no-preference)');

  let account = null;
  let workspace = null;
  let thread = null;
  const meter = window.LoomUsage.createSessionMeter(el('session-usage'), () => {
    if (thread) refreshUsage(thread);
  });
  let login = null;
  let navigationVersion = 0;
  let disconnectedDrafts = null;
  const jump = element('button', 'chat-jump', '↓ 回到最新');
  jump.id = 'jump-latest';
  jump.type = 'button';
  jump.hidden = true;
  el('status').before(jump);
  const stop = element('button', 'chat-stop', '停止');
  stop.id = 'stop-run';
  stop.type = 'button';
  stop.title = '停止这次运行';
  stop.hidden = true;
  el('send').before(stop);
  const desk = window.createLoomDesk({
    uid,
    agentAvatar, avatarOptions,
    projectLabel:resources.projectLabel,
    recordChat: rememberChatLocation,
    recordView: rememberDeskLocation,
    showChat,
    newChat,
    request: (path, options) => request(account, path, options),
    signIn: showCredentials,
    closeDrawer: () => drawer(false),
    currentAgent,
    listAgents: () => account?.agents || [],
    canChat: agentId => !!account?.chatAgents.some(agent => agent.id === agentId),
    currentSession: () => thread?.session.id,
    sessionTitle: titleFor,
    configureAgent,
    draftWithAgent: draftWithAgent,
    async reloadAgents(saved) {
      const who=account;
      const agents=saved ? who.agents.map(a => a.id === saved.id ? saved : a) : await request(who,'agents');
      if(account!==who)return;
      account.agents=agents;
      renderAgents();
      if (workspace) {
        const updated = account.chatAgents.find(a => a.id === workspace.agent.id);
        if (updated) {
          const previous = workspace.agent;
          workspace.agent = updated;
          updateAgentSelection();
          if (previous.name !== updated.name || portraitFor(previous) !== portraitFor(updated)) {
            for (const label of messages.querySelectorAll('.message-assistant .message-label')) {
              const avatar = label.querySelector('.agent-avatar');
              if (avatar) setAvatar(avatar, updated);
              const name = Array.from(label.childNodes).find(n => n.nodeType === Node.TEXT_NODE);
              if (name && name.data === (previous.name || previous.id)) name.data = updated.name || updated.id;
            }
          }
          updateControls();
          loadHints(workspace);
          loadProjects(workspace);
        } else {
          stopWorkspace();
          updateControls();
          if (el('desk-panel').hidden) await unavailableChat('agent');
        }
      }
    },
    async chat(agentId, sessionId) {
      await showChat({ agentId, sessionId });
    },
  });
  window.createLoomShell?.({
    currentAgent,
    listAgents: () => account?.chatAgents || [],
    listHints: () => {
      const w=workspace;
      return w?.hints.map(hint=>({label:hint[1],action:()=>useHint(w,hint)})) || [];
    },
    inbox: desk.inbox,
    openAgent: id => showChat({ agentId: id }),
    openSession: (agentId, sessionId) => showChat({agentId, sessionId}),
    async listSessions() {
      const who = account, agent = currentAgent();
      if (!who || !agent) return [];
      const rows = workspace?.agent.id === agent && workspace.listed ? workspace.sessions :
        (await request(who,'sessions?agent_id=' + pathId(agent) + '&include=preview')).reverse();
      if (account !== who || currentAgent() !== agent) return [];
      return rows.filter(s => s.owner === who.identity.owner && !s.chat_route).map(s => ({id: s.id, agent, title: titleFor(s)}));
    },
    listTools: async () => {
      const w = workspace;
      if (!account || !w) return [];
      const selection = selectedResources(w);
      const rows = await preview(w);
      return workspace === w && resources.equal(selectedResources(w), selection) ? rows : [];
    },
    draft: async (text, agentId) => { await showChat({agentId}); return putDraft(text); },
    newChat,
    openDesk: section => desk.open(section, undefined, { root: true }),
  });

  function currentAgent() {
    return workspace?.agent.id || account?.chatAgents?.[0]?.id;
  }

  async function draftWithAgent(id,text) {
    if (!account?.chatAgents.some(agent=>agent.id===id)) throw new Error('此 Agent 不可用');
    desk.close({ silent: true });
    drawer(false);
    const w=await openAgent(id,null,true);
    if (w && workspace===w) putDraft(text);
  }

  function putDraft(text) {
    if (!account) { showCredentials(); return; }
    if (!workspace?.listed || workspace.creating || (thread && !thread.loaded)) return;
    prompt.value = prompt.value.trim() ? prompt.value.trimEnd() + '\n' + text : text;
    prompt.dispatchEvent(new Event('input'));
    prompt.focus();
  }

  function element(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text != null) node.textContent = text;
    return node;
  }

  function uid() {
    return Array.from(crypto.getRandomValues(new Uint8Array(16)), n => n.toString(16).padStart(2, '0')).join('');
  }

  function setStatus(text = '', kind = '') {
    if (el('status').textContent !== text) el('status').textContent = text;
    el('status').dataset.kind = kind;
  }

  function extras(create=false) {
    if (!account || !workspace) return;
    const key=thread?'session:'+thread.session.id:'agent:'+workspace.agent.id;
    if (create && !account.extras.has(key)) account.extras.set(key,{});
    return account.extras.get(key);
  }
  function renderAttachment(options){
    const chips=el('compose-chips');
    if(chips.dataset.item===(options?.attachment?.id||''))return;
    chips.dataset.item=options?.attachment?.id||'';
    chips.replaceChildren();
    if(!options?.attachment)return;
    const remove=element('button','desk-button',options.attachment.name+' ×');
    remove.type='button';remove.title='移除附件';
    remove.addEventListener('click',()=>{
      if(remove.disabled||!extras())return;
      delete options.attachment;updateControls();
    });
    chips.append(remove);
  }

  function credentialsError(text = '') {
    el('credential-error').textContent = text;
    el('credential-error').hidden = !text;
  }

  function showCredentials() {
    if (login?.restoring) cancelLogin();
    credentialsError();
    if (!dialog.open) dialog.showModal();
    el('token-input').focus();
  }

  async function readLoginData(candidate, path) {
    const signal = candidate.controller.signal;
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        return await request(candidate, path);
      } catch (error) {
        if (!(error instanceof TypeError) || signal.aborted) throw error;
        if (attempt === 1) {
          throw new Error('连接中断，两次请求均未收到完整响应。请检查网络后重试。接口：' + location.origin + '/api/' + path);
        }
        await new Promise(resolve => setTimeout(resolve, 350));
        signal.throwIfAborted();
      }
    }
  }

  async function request(identity, path, {body, method, key, signal = identity.controller.signal, stream = false} = {}) {
    const headers = identity.session ? {'X-Loom-WebUI': identity.session} : {Authorization: 'Bearer ' + identity.token};
    if (body) headers['Content-Type'] = 'application/json';
    if (key) headers['Idempotency-Key'] = key;
    if (stream) headers.Accept = 'text/event-stream';
    const response = await fetch('/api/' + path, {
      method: method || (body ? 'POST' : 'GET'), mode: 'same-origin', credentials: identity.session ? 'same-origin' : 'omit',
      cache: 'no-store', redirect: 'error', signal, headers,
      body: body ? JSON.stringify(body) : undefined,
    });
    if (!response.ok) {
      const detail = await response.json().catch(() => ({}));
      const error = new Error(response.status === 401 ? '凭据无效，请重新连接。' :
        'HTTP ' + response.status + (detail.error ? ' · ' + detail.error : ''));
      error.status = response.status;
      if (response.status === 401 && identity === account) {
        disconnect(true);
        showCredentials();
        credentialsError(error.message);
      }
      throw error;
    }
    return stream ? response : response.json();
  }

  function drawer(open) {
    const wasOpen = document.body.classList.contains('sidebar-open');
    open = open && mobile.matches;
    document.body.classList.toggle('sidebar-open', open);
    el('sidebar-toggle').setAttribute('aria-expanded', String(open));
    document.querySelector('main').inert = open;
    el('sidebar').inert = mobile.matches && !open;
    if (open) el('sidebar-close').focus();
    else if (wasOpen && mobile.matches) el('sidebar-toggle').focus();
  }

  function stopThread() {
    if (thread) {
      if (thread.loaded && scroll.clientHeight) {
        account.reading.set(thread.session.id, {top: scroll.scrollTop, following: thread.following});
      }
      clearTimeout(thread.timer);
      thread.controller.abort();
      thread.feed?.abort();
      cancelAnimationFrame(thread.paint);
    }
    thread = null;
    meter.clear();
    prompt.value = '';
    messages.replaceChildren();
    el('empty-state').hidden = false;
    el('thread-title').textContent = '新会话';
    jump.hidden = true;
    setStatus();
  }

  function stopWorkspace() {
    stopThread();
    workspace?.controller.abort();
    workspace = null;
    sessionList.replaceChildren();
    updateAgentSelection();
    el('capability-prompts').replaceChildren();
    el('capability-prompts').hidden = true;
  }

  function disconnect(keepDrafts = false) {
    ++navigationVersion;
    sessionDialog.close('');
    agentDialog.close();
    agentForm.reset();
    const chatDrafts=keepDrafts && desk.inbox.saveDrafts();
    desk.reset();
    stopWorkspace();
    account?.controller.abort();
    if (keepDrafts && account) {
      const {identity, drafts, emptyDrafts, extras, reading, titles, lastSessions, pending, controls} = account;
      disconnectedDrafts = {identity, chatDrafts, drafts, emptyDrafts, extras, reading, titles, lastSessions, pending, controls};
    } else if (!keepDrafts) disconnectedDrafts = null;
    account = null;
    agentList.replaceChildren();
    updateAgentSelection();
    if (!keepDrafts) history.replaceState(null, '', location.pathname + location.search);
    el('token-input').value = '';
    updateControls();
  }

  function updateControls() {
    el('composer-area').hidden = !account;
    const pending = account?.pending.get(thread?.session.id);
    const control = account?.controls.get(thread?.session.id);
    const ready = !workspace?.creating && !workspace?.preparing && !thread?.savingWorkspace &&
      (thread ? thread.loaded && !pending?.busy && !control?.busy : workspace?.listed);
    projectPicker.disabled = !ready;
    if (!workspace) el('workspace-picker').hidden = true;
    el('session-details').hidden=!thread?.loaded;
    el('attach-image').disabled=!ready || !!thread?.active;
    el('goal-toggle').disabled=!ready || !!thread?.active;
    const options = extras();
    el('goal-toggle').setAttribute('aria-pressed',String(!!options?.goal));
    const offer = ready && canSuggest(thread);
    const suggestion = offer && thread.suggestion;
    el('suggest-next').hidden = !offer || !!suggestion;
    el('suggest-next').disabled = !!thread?.suggesting;
    el('suggest-next').textContent = thread?.suggesting ? '推荐中…' : '推荐';
    el('suggested-draft').hidden = !suggestion;
    el('suggested-draft').disabled = !!thread?.accepting;
    renderAttachment(options);
    el('new-agent').disabled = !!account?.creating;
    el('logout').hidden = !account;
    el('connection-state').textContent = account ? account.identity.owner : '连接账户';
    prompt.disabled = !ready;
    const retry = pending?.error && pending.text === prompt.value.trim();
    const active = thread?.active;
    const blank = !prompt.value.trim();
    const canContinue = ready && blank && !active && !options?.uploading && !options?.attachment && !options?.goal;
    el('send').disabled = !ready || !!options?.uploading || (blank && !canContinue) || (active?.status === 'waiting_delivery' && !retry);
    stop.hidden = !active || active.status === 'waiting_delivery';
    stop.disabled = !!control?.busy || !!pending?.busy;
    const agentName = workspace?.agent.name || workspace?.agent.id || 'Agent';
    prompt.placeholder = suggestion || (thread?.question ? '回答 Agent 的问题…' : active && active.status !== 'waiting_delivery' ? '补充说明，发给这次运行…' : '给 ' + agentName + ' 发消息，/ 选操作，@ 选工具');
    const sendLabel = canContinue ? (thread?.historyLength ? '继续运行' : '运行') :
      thread?.question ? '发送回答' : active && active.status !== 'waiting_delivery' ? '补充输入' : '发送消息';
    el('send-label').textContent = canContinue ? sendLabel : '';
    el('run-hint').hidden = !canContinue || !!suggestion;
    el('send-keys').hidden = blank || el('send').disabled;
    el('send').querySelector('.icon-run').hidden = !canContinue;
    el('send').title = sendLabel;
    el('send').setAttribute('aria-label', sendLabel);
    el('capability-prompts').hidden = !ready || !workspace?.hints.length || !!thread?.historyLength || !!thread?.active;
    const action = el('empty-action');
    action.hidden = !!thread || (!!workspace && !workspace.listFailed);
    action.textContent = !account ? '连接账户' : !workspace ? '新建 Agent' :
      workspace.listFailed ? '重新读取会话' : '新建会话';
    action.disabled = !!account?.creating || !!workspace?.creating;
    if (!thread) {
      el('empty-title').textContent = !account ? '开始对话' : !workspace ? '创建你的第一个 Agent' : '想一起处理什么？';
      el('empty-description').textContent = !account ? '连接 Loom 账户，继续和你的 Agent 聊天。' : '';
    } else {
      el('empty-title').textContent = '想一起处理什么？';
      el('empty-description').textContent = '';
    }
  }

  async function configureAgent(agentId, initial = 'profile') {
    const who = account, version = navigationVersion;
    const current = () => account === who && navigationVersion === version && !document.querySelector('dialog[open]');
    try {
      await desk.configureAgent(agentId, {initial, canOpen:current, onSaved:confirmation => {
        if (!confirmation || account !== who || navigationVersion !== version || workspace?.agent.id !== agentId) return;
        const status = el('status');
        if (!status.textContent || status.dataset.kind === 'saved') setStatus(confirmation, 'saved');
      }});
    } catch (e) {
      if (current()) setStatus('无法读取 Agent 设置。' + e.message, 'error');
    }
  }

  function renderAgents() {
    account.chatAgents = account.agents.filter(a => a.owner === account.identity.owner);
    desk.inbox.agentsChanged();
    agentList.replaceChildren(...account.chatAgents.map(agent => {
      const entry = element('div', 'agent-entry');
      const heading = element('div', 'agent-heading');
      const button = element('button', 'agent-row');
      button.type = 'button';
      button.dataset.agentId = agent.id;
      button.setAttribute('aria-label', agent.name || agent.id);
      const copy = element('span', 'agent-copy');
      const name = element('span', 'agent-name', agent.name || agent.id);
      name.title = agent.name || agent.id;
      const preview = element('span', 'agent-preview');
      setAgentPreview(preview, account.agentPreviews.get(agent.id) || previewLine(agent.description));
      copy.append(name, preview);
      button.append(agentAvatar(agent), copy);
      button.addEventListener('click', () => {
        if (workspace?.agent.id === agent.id && workspace.listed && el('desk-panel').hidden) {
          button.setAttribute('aria-expanded', String(button.getAttribute('aria-expanded') !== 'true'));
          return;
        }
        showChat({agentId: agent.id, keepDrawer: true});
      });
      const access = element('button', 'icon-button agent-access');
      access.type = 'button';
      access.title = 'Agent 设置 · ' + (agent.name || agent.id);
      access.setAttribute('aria-label', access.title);
      access.setAttribute('aria-haspopup', 'dialog');
      access.setAttribute('aria-controls', 'desk-dialog');
      const sliders = element('span', 'icon icon-sliders');
      sliders.setAttribute('aria-hidden', 'true');
      access.append(sliders);
      access.addEventListener('click', async () => {
        access.disabled = true;
        try { await configureAgent(agent.id); }
        finally { access.disabled = false; }
      });
      const add = element('button', 'icon-button agent-new-session');
      add.type = 'button';
      add.dataset.agentId = agent.id;
      add.title = '为 ' + (agent.name || agent.id) + ' 新建会话';
      add.setAttribute('aria-label', add.title);
      const plus = element('span', 'icon icon-plus');
      plus.setAttribute('aria-hidden', 'true');
      add.append(plus);
      add.addEventListener('click', async () => {
        add.disabled = true;
        try { await newChat(agent.id); }
        finally { add.disabled = false; }
      });
      heading.append(button, access, add);
      entry.append(heading);
      return entry;
    }));
    updateAgentSelection();
    updateControls();
  }

  function setAgentPreview(node, value = '') {
    node.textContent = value || '';
    node.title = value || '';
    node.hidden = !value;
  }

  function updateAgentSelection() {
    const agent = workspace?.agent;
    let listParent = el('session-list-parking');
    for (const button of agentList.querySelectorAll('.agent-row')) {
      const selected = button.dataset.agentId === agent?.id;
      button.setAttribute('aria-expanded', String(selected));
      const entry = button.closest('.agent-entry');
      entry.classList.toggle('active', selected);
      if (selected) {
        button.setAttribute('aria-current', 'true');
        button.setAttribute('aria-controls', 'session-list');
        listParent = entry;
      } else {
        button.removeAttribute('aria-current');
        button.removeAttribute('aria-controls');
      }
    }
    if (sessionList.parentElement !== listParent) listParent.append(sessionList);
    el('thread-agent-name').textContent = agent ? (agent.name || agent.id) : account ? '对话' : 'Loom';
    setAvatar(el('thread-agent-avatar'), agent);
    const changeAvatar = el('thread-avatar-button');
    changeAvatar.disabled = !agent;
    changeAvatar.title = agent ? 'Agent 设置' : '';
    changeAvatar.setAttribute('aria-label', agent ? '打开 ' + (agent.name || agent.id) + ' 的设置' : 'Loom');
  }

  function previewLine(text = '') {
    const line = (text || '').trimStart().slice(0, 240).split(/[\r\n\u2028\u2029]/, 1)[0];
    return Array.from(line.trim().replace(/\s+/g, ' ')).slice(0, 100).join('');
  }

  function updateConversationPreview(items, from) {
    const agent = workspace.agent;
    for (let i = items.length - 1; i >= from; i--) {
      const {role, content} = items[i];
      if (role !== 'user' && role !== 'assistant') continue;
      let text = typeof content === 'string' ? content : '';
      if (Array.isArray(content)) {
        text = content.find(part => part.type === 'text')?.text ||
          (content.some(isChatImage) ? '图片' : '');
      }
      const preview = previewLine(text);
      if (preview && thread) desk.inbox.updateSession(thread.session, preview, items[i].created_at);
      if (!preview) continue;
      if (account.agentPreviews.get(agent.id) !== preview) {
        account.agentPreviews.set(agent.id, preview);
        const node = agentList.querySelector('.agent-entry.active .agent-preview');
        if (node) setAgentPreview(node, preview);
      }
      break;
    }
  }

  function selectedResources(w) {
    return thread ? resources.selected(thread.session) :
      (w.draftResources || resources.defaults(w.agent));
  }

  function preview(w) {
    const path = 'agents/' + pathId(w.agent.id) + '/tools';
    const signal = w.controller.signal;
    // Omission lets the server apply defaults, even before discovery
    // finishes. Empty arrays are an explicit request to omit all resources.
    const body = thread ? {session_id:thread.session.id} : w.draftResources || {};
    return request(account, path + '/preview', {body, signal});
  }

  async function readCatalog(identity, agent, signal) {
    const path = 'agents/' + pathId(agent.id);
    const capabilities = await request(identity, path + '/capabilities', {signal});
    return {capabilities};
  }

  // Resolve the running directory on demand. A new selection or a catalog
  // refresh does not retroactively alter tools already offered to the model.
  const runDirectory = el('run-directory');
  async function renderRunTools() {
    const active = thread?.active;
    const output = el('run-tools');
    const current = () => thread?.active?.id === active?.id &&
      thread?.active?.tool_directory_revision === active?.tool_directory_revision;
    runDirectory.hidden = !active;
    if (!active) runDirectory.open = false;
    if (!active || !runDirectory.open) { output.replaceChildren(); return; }
    output.textContent = '正在读取本轮工具…';
    try {
      const tools = await request(account, 'runs/' + pathId(active.id) + '/tools', {signal:thread.controller.signal});
      if (!current()) return;
      const rows = tools.map(tool => {
        const source = tool.binding?.source;
        const target = [tool.target, tool.binding?.instance, source?.channel, source?.app].filter(Boolean);
        return element('div', '', [tool.model_name || tool.id, ...target].join(' · '));
      });
      output.replaceChildren(...rows);
      if (!rows.length) output.textContent = '本轮尚无生效工具。';
    } catch (error) {
      if (current()) output.textContent = '本轮工具读取失败，重新展开可重试。';
    }
  }
  runDirectory.addEventListener('toggle', renderRunTools);

  function renderProjectPicker(w) {
    renderRunTools();
    const selected = selectedResources(w);
    const rows = resources.byRef(w.capabilities || []);
    const labels = selected.selection.map(item => rows.get(item.ref)).filter(Boolean).filter(row => row.ready);
    const names = labels.map(resources.label);
    const missing = w.capabilities && resources.missing(w, selected).length;
    const scope = thread?.active ? '下次运行' : thread ? '本会话' : '新会话';
    const configured = selected.selection.length;
    const summary = selected.selection.map(item => {
      const row = rows.get(item.ref);
      if (!row?.ready) return '原选择已不可用';
      const count = item.actions ? ' · 指定 ' + item.actions.length + ' 项' : ' · 整项';
      return (row.target || resources.label(row)) + count;
    });
    el('workspace-picker').hidden = false;
    let caption = scope + '未选外部能力';
    if (configured) caption = names.length ? scope + '已选' : scope;
    if (!w.capabilities) caption = w.catalogFailed ? '能力目录加载失败' : '正在读取能力目录…';
    el('workspace-scope').textContent = caption;
    el('workspace-projects').hidden = !names.length;
    el('workspace-names').replaceChildren(names[0] || '');
    if (names.length > 1) el('workspace-names').append(element('span', 'second-project', '、' + names[1]));
    el('workspace-extra').hidden = names.length < 2;
    if (names.length > 1) {
      el('workspace-extra').replaceChildren(
        element('span', 'compact-count', '+' + (names.length - 1)),
        element('span', 'wide-count', names.length > 2 ? '+' + (names.length - 2) : ''));
    }
    el('workspace-warning').hidden = !w.capabilities || !missing;
    el('workspace-warning').textContent = missing + ' 项不可用';
    const action = w.capabilities ? (configured ? '更改' : '选择') : (w.catalogFailed ? '重试' : '');
    el('workspace-action').textContent = action;
    projectPicker.title = w.capabilities ? summary.join(' · ') : '';
    projectPicker.setAttribute('aria-label', w.capabilities ?
      [action + scope + '的外部能力', projectPicker.title].filter(Boolean).join('，') : caption + action);
  }

  async function loadProjects(w) {
    const current = w.projectRequest = (w.projectRequest || 0) + 1;
    try {
      const catalog = await readCatalog(account, w.agent, w.controller.signal);
      if (workspace !== w || w.projectRequest !== current) return;
      Object.assign(w, catalog);
      renderProjectPicker(w);
    } catch (e) {
      if (workspace === w && w.projectRequest === current) {
        w.catalogFailed = true;
        renderProjectPicker(w);
        setStatus('无法读取外部能力。' + e.message, 'error');
      }
    }
  }

  projectPicker.addEventListener('click', async () => {
    const w = workspace, t = thread;
    if (!w || projectPicker.disabled || sessionDialog.open) return;
    const {selection} = await chooseProject(w.agent, {editing:true}) || {};
    if (!selection || workspace !== w || thread !== t) return;
    if (!t) {
      w.draftResources = selection;
      renderProjectPicker(w);
      loadHints(w);
      return;
    }
    const patch = resources.changes(selectedResources(w), selection);
    if (!Object.keys(patch).length) return;
    t.savingWorkspace = true;
    updateControls();
    try {
      const saved = await request(account, 'sessions/' + pathId(t.session.id), {
        method:'PATCH', body:{...patch, expected_revision:t.session.revision}, signal:w.controller.signal
      });
      Object.assign(t.session, saved);
      if (thread === t) {
        loadHints(w);
        setStatus('外部能力已更新，从下一次运行生效。');
      }
    } catch (e) {
      if (thread === t) setStatus('未能调整会话工具。' + e.message, 'error');
    } finally {
      t.savingWorkspace = false;
      if (workspace === w) { renderProjectPicker(w); updateControls(); }
    }
  });

  function sessionTitle(s) {
    return s.title || s.first_user_preview || account.titles.get(s.id);
  }

  function titleFor(s) {
    const title = sessionTitle(s);
    if (title) return title;
    const date = new Date(s.created_at * 1000);
    const stamp = Number.isFinite(date.getTime()) ? date.toLocaleString('zh-CN', {
      month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false,
    }) + ' · ' : '';
    return stamp + s.id.slice(-6);
  }

  function renderSessions() {
    const agentId = workspace.agent.id;
    desk.inbox.sessionsChanged(workspace.sessions);
    sessionList.replaceChildren(...workspace.sessions.map(s => {
      const item = document.createElement('li');
      const button = element('button', 'session-button', titleFor(s));
      button.type = 'button';
      button.title = titleFor(s);
      if (s.id === thread?.session.id) button.setAttribute('aria-current', 'true');
      button.addEventListener('click', () => showChat({agentId, sessionId: s.id}));
      item.append(button);
      return item;
    }));
  }

  async function useHint(w, [id, label, text]) {
    if (prompt.disabled || workspace!==w) return;
    const before=thread, latest=await loadHints(w);
    if (workspace!==w || thread!==before) return;
    if (latest?.some(choice=>choice[0]===id && choice[1]===label && choice[2]===text)) putDraft(text);
    else setStatus('可用工具已更新，请重新选择。');
  }

  async function loadHints(w) {
    const check = ++w.hintCheck;
    const path = JSON.stringify(selectedResources(w));
    if (w.hintPath !== path) {
      w.hintPath = path;
      w.hints = [];
      el('capability-prompts').replaceChildren();
      updateControls();
    }
    try {
      const directory = await preview(w);
      if (w !== workspace || w.hintCheck !== check) return;
      const tools = new Set(directory.filter(t => t.source === 'builtin').map(t => t.id));
      const choices = [
        ['sessions.history', '回顾会话', '请回顾这段会话，总结我们已做的决定和待办事项。'],
        ['search_notes', '查找笔记', '请查找这段会话中已有的笔记，列出它们记录了什么。'],
        ['harness.inspect', '查看宿主配置', '请查看当前宿主的版本，以及我可以使用哪些 Agent 模板。'],
        ['self.update', '调整 Agent 配置', '我想调整你的配置。请先说明你现在能修改哪些设置，并问我想改什么。'],
      ];
      const plugin = w.agent.grants?.plugins?.[0];
      if (plugin) choices.push(['plugins.get', '查看授权插件', '请查看授权插件 ' + plugin + ' 的配置和启用状态。']);
      const contributed = [];
      for (const tool of [...directory].sort((a,b) => Number(b.direct === true) - Number(a.direct === true))) {
        const suggestion = tool.webui?.suggestion;
        if (typeof suggestion?.label === 'string' && typeof suggestion?.prompt === 'string') {
          const label = suggestion.label.trim(), text = suggestion.prompt.trim();
          if (label && text && label.length <= 64 && text.length <= 1200) contributed.push([tool.id, label, text]);
        }
        if (tool.source !== 'oi' || !tool.binding?.source) continue;
        const name = tool.model_name || tool.binding.member;
        const route = tool.target ? '，指定 target="' + tool.target + '"' : '';
        const usage = (tool.direct ? '请用 ' + name :
          '请通过 search_tools 查找 ' + name + '，再用 Code Mode 调用它') + route + '，';
        if (tool.binding.source.app === 'loom-oi' && tool.binding.source.action === 'list_hosts') {
          contributed.push([tool.id, '查看在线主机', usage + ' 查看我能访问的主机和在线状态。']);
        }
        if (tool.binding.source.action === 'list_skills') {
          contributed.push([tool.id, '浏览主机 Skill', usage + ' 列出目标主机上可用的 Skill，并用一句话介绍每项用途。']);
        }
      }
      const seen = new Set();
      w.hints = [...contributed, ...choices.filter(([id]) => tools.has(id))].filter(([,label,text]) => {
        if (seen.has(label) || seen.has(text)) return false;
        seen.add(label); seen.add(text);
        return true;
      });
      el('capability-prompts').replaceChildren(...w.hints.slice(0,6).map(hint => {
        const label=hint[1];
        const button = element('button', 'capability-prompt', label);
        button.type = 'button';
        button.setAttribute('aria-label',label);
        button.addEventListener('click', async () => {
          if (prompt.disabled || button.disabled) return;
          button.disabled = true;
          await useHint(w,hint);
        });
        return button;
      }));
      updateControls();
      return w.hints;
    } catch {
      if (w === workspace && w.hintCheck === check) {
        w.hints = [];
        el('capability-prompts').replaceChildren();
        updateControls();
      }
    }
  }

  async function openAgent(agentId, preferredSession, blank = false, replaceLocation = false) {
    const version = navigationVersion;
    stopWorkspace();
    const agent = account.chatAgents.find(a => a.id === agentId);
    if (!agent) { updateControls(); return; }
    const w = {agent, preferredSession, sessions: [], hints: [], hintCheck: 0, controller: new AbortController()};
    workspace = w;
    sessionList.setAttribute('aria-busy', 'true');
    delete sessionList.dataset.state;
    renderProjectPicker(w);
    updateAgentSelection();
    prompt.value = account.emptyDrafts.get(agent.id) || '';
    updateControls();
    loadHints(w);
    loadProjects(w);
    try {
      const sessions = await request(account, 'sessions?agent_id=' + pathId(agent.id) + '&include=preview', {signal: w.controller.signal});
      if (w !== workspace) return;
      w.sessions = sessions.filter(s => s.owner === account.identity.owner && !s.chat_route).reverse();
      if (preferredSession && !w.sessions.some(s => s.id === preferredSession)) {
        stopWorkspace();
        updateControls();
        if (navigationVersion === version) await unavailableChat('session');
        return;
      }
      w.listed = true;
      sessionList.setAttribute('aria-busy', 'false');
      renderSessions();
      const selected = preferredSession || account.lastSessions.get(agent.id);
      const initial = !blank && (w.sessions.find(s => s.id === selected) || w.sessions[0]);
      if (initial) await openThread(initial, replaceLocation);
      else rememberChatLocation(replaceLocation);
      return w;
    } catch (e) {
      if (w === workspace) {
        w.listFailed = true;
        sessionList.setAttribute('aria-busy', 'false');
        sessionList.dataset.state = 'error';
        setStatus('无法读取会话。' + e.message, 'error');
      }
    } finally {
      if (w === workspace) updateControls();
    }
  }

  function showAgentForm() {
    if (!account) { drawer(false); showCredentials(); return; }
    if (account.creating || agentDialog.open) return;
    agentForm.reset();
    agentForm.dataset.agentId = 'assistant-' + uid().slice(0, 12);
    avatarOptions(el('new-agent-card'), el('agent-portraits'), el('new-agent-preview'),
      window.LoomAppearance.nextPortrait(account.agents));
    el('new-agent-error').hidden = true;
    updateAgentForm();
    agentDialog.showModal();
  }

  function updateAgentForm() {
    const busy = !!account?.creating;
    for (const input of agentForm.elements) input.disabled = busy;
    el('new-agent-submit').disabled = busy || !agentNameInput.value.trim();
    el('new-agent-submit').textContent = busy ? '创建中…' : '创建';
  }

  async function saveAgentForm(event) {
    event.preventDefault();
    const identity = account;
    const name = agentNameInput.value.trim();
    if (!identity || identity.creating || !name) return;
    const configureAccess = agentForm.elements.configureAccess.checked;
    const id = agentForm.dataset.agentId;
    const avatar = {preset:agentForm.elements.portrait.value};
    identity.creating = true;
    el('new-agent-error').hidden = true;
    updateAgentForm();
    updateControls();
    try {
      let agent;
      try {
        agent = await request(identity, 'agents', {body: {
          id, name, webui: {avatar}, template: {id: 'standard', source: 'loom'},
        }});
      } catch (e) {
        if (e.status !== 409) throw e;
        agent = await request(identity, 'agents/' + pathId(id));
      }
      if (identity !== account) return;
      agentDialog.close();
      identity.agents = [agent, ...identity.agents.filter(a => a.id !== agent.id)];
      renderAgents();
      if (!configureAccess && document.body.classList.contains('in-inbox')) {
        await desk.open('inbox',undefined,{root:true});
        return;
      }
      await showChat({agentId: agent.id});
      agentList.querySelector('.agent-row[aria-current]')?.scrollIntoView({block:'nearest'});
      if (configureAccess && identity === account && workspace?.agent.id === agent.id)
        await configureAgent(agent.id, 'workspaces');
    } catch (e) {
      if (identity === account) {
        el('new-agent-error').textContent = '创建 Agent 失败。' + e.message;
        el('new-agent-error').hidden = false;
      }
    } finally {
      identity.creating = false;
      if (identity === account) { updateAgentForm(); updateControls(); }
    }
  }

  async function createSession({selection, inherit}, sendFirstMessage, replaceLocation) {
    if (!account) { drawer(false); showCredentials(); return; }
    const w = workspace;
    if (!w?.listed || w.creating) return;
    const identity = account;
    const previousThread = thread;
    const draft = previousThread ? '' : prompt.value;
    const id = w.newSessionId ||= 'ses_' + uid();
    w.creating = true;
    updateControls();
    try {
      let session;
      try {
        // Omit selection so the server applies the Agent's defaults at creation.
        // An explicit draft, including an empty list, always takes precedence.
        const body = {id, agent_id:w.agent.id};
        if (!inherit) Object.assign(body, selection);
        session = await request(identity, 'sessions', {body});
      } catch (e) {
        if (e.status !== 409) throw e;
        session = await request(identity, 'sessions/' + pathId(id));
        if (session.agent_id !== w.agent.id) throw e;
        if (!resources.equal(resources.selected(session), selection)) {
          w.newSessionId = null;
          throw Error('上次创建的会话使用了不同的外部能力。请重新选择后再试。');
        }
      }
      if (w !== workspace) return;
      w.newSessionId = null;
      delete w.draftResources;
      w.sessions = [session, ...w.sessions.filter(s => s.id !== session.id)];
      if (previousThread !== thread) { renderSessions(); return; }
      if (draft) {
        identity.drafts.set(session.id, draft);
        identity.emptyDrafts.delete(w.agent.id);
      }
      const staged = identity.extras.get('agent:' + w.agent.id);
      if(!previousThread && staged){
        identity.extras.set('session:'+session.id,staged);
        identity.extras.delete('agent:'+w.agent.id);
      }
      drawer(false);
      await openThread(session, replaceLocation);
      if (thread?.session.id === session.id) {
        w.creating = false;
        updateControls();
        if (sendFirstMessage && thread.loaded) await send();
        else prompt.focus();
      }
    } catch (e) {
      if (w === workspace) setStatus('创建会话失败。' + e.message, 'error');
    } finally {
      w.creating = false;
      if (w === workspace) updateControls();
    }
  }

  function openThread(session, replaceLocation = false) {
    stopThread();
    const reading = account.reading.get(session.id);
    const t = {session, controller: new AbortController(), historyLength: 0, failures: 0, writes: 0,
      runAnchors: new Map(), runBadges: new Map(),
      following: reading?.following ?? true, restoreTop: reading?.top, work: null};
    thread = t;
    agentList.querySelector('.agent-row[aria-current]')?.setAttribute('aria-expanded', 'true');
    renderProjectPicker(workspace);
    loadHints(workspace);
    meter.start();
    account.lastSessions.set(workspace.agent.id,session.id);
    rememberChatLocation(replaceLocation);
    el('thread-title').textContent = sessionTitle(session) || '新会话';
    prompt.value = account.drafts.get(session.id) || '';
    renderSessions();
    updateControls();
    setStatus('正在读取对话…');
    return refresh(t);
  }

  function message(role, label, content) {
    const row = element('article', 'message message-' + role);
    const body = element('div', 'message-content');
    if (role === 'assistant' && content && window.LoomText) window.LoomText.render(body, content);
    else body.textContent = content;
    const heading = element('div', 'message-label', label);
    if (role === 'assistant') heading.prepend(agentAvatar(workspace.agent));
    row.append(heading, body);
    return row;
  }

  function writeLocation(params, replace, chat) {
    const hash = '#' + params.toString();
    const method = replace || hash === location.hash ? 'replaceState' : 'pushState';
    history[method]({chat}, '', hash);
  }

  function rememberChatLocation(replace = false) {
    if (!account || !el('desk-panel').hidden) return;
    const params = new URLSearchParams();
    if (workspace) {
      params.set('agent', workspace.agent.id);
      if (thread) params.set('session', thread.session.id);
    } else params.set('view', 'chat');
    writeLocation(params, replace);
  }

  function rememberDeskLocation(section, id, replace = false, restoring = false) {
    ++navigationVersion;
    const params = new URLSearchParams({view: section});
    if (id) params.set('id', id);
    const current = workspace ? {agent: workspace.agent.id, session: thread?.session.id} : undefined;
    const chat = restoring || !el('desk-panel').hidden ? history.state?.chat || current : current;
    writeLocation(params, replace, chat);
  }

  function unavailableChat(target) {
    const message = target === 'agent'
      ? '无法打开指定的 Agent。请从当前账户可对话的 Agent 中选择。'
      : '无法打开指定的会话。请确认会话和 Agent 属于当前账户。';
    return desk.open('overview', undefined, { root: true, replace: true, message });
  }

  async function showChat({agentId, sessionId, fromLocation = false, keepDrawer = false} = {}) {
    const version = ++navigationVersion;
    if (!keepDrawer) drawer(false);
    if (!account) {
      rememberDeskLocation('chat');
      showCredentials();
      return;
    }
    const saved = sessionId || agentId ? null : history.state?.chat;
    const id = agentId || saved?.agent || workspace?.agent.id;
    const requested = account.chatAgents.find(a => a.id === id);
    if (agentId && !requested) return unavailableChat('agent');
    const agent = requested || account.chatAgents[0];
    if (sessionId && !agent) return unavailableChat('session');
    const session = sessionId || (agent?.id === saved?.agent && saved?.session);
    desk.close({ silent: true });
    if (agent && (workspace?.agent.id !== agent.id || !workspace?.listed)) {
      await openAgent(agent.id, session, false, fromLocation);
    } else if (session && thread?.session.id !== session) {
      const target = workspace?.sessions.find(s => s.id === session);
      if (target) await openThread(target, fromLocation);
      else if (agent) await openAgent(agent.id, session, false, fromLocation);
    }
    if (!el('desk-panel').hidden || navigationVersion !== version || workspace?.listFailed) return;
    rememberChatLocation(fromLocation);
    if (document.body.classList.contains('sidebar-open')) return;
    if (!prompt.disabled) prompt.focus({preventScroll: true});
    else el('empty-action').focus({preventScroll: true});
  }

  // A new conversation only inherits the destination Agent's current defaults,
  // or its own unsent draft. Editing an existing one starts from its saved sets.
  async function chooseProject(agent, {sendFirstMessage, editing, showPicker}) {
    const identity = account, source = workspace, originalThread = thread, navigation = navigationVersion;
    const draft = !thread && source?.agent.id === agent.id ? source.draftResources : undefined;
    const hint = el('new-session-hint'), create = el('new-session-create');
    const retry = el('new-session-retry'), manage = el('new-session-manage');
    const access = el('session-agent-access');
    const controller = new AbortController();
    const {signal} = controller;
    const current = () => !signal.aborted && identity === account && navigation === navigationVersion &&
      (!editing || (originalThread === thread && source === workspace)) &&
      (!sendFirstMessage || (source === workspace && !thread && el('desk-panel').hidden));
    let catalog, selected, preferred, poll, previous, catalogVersion = 0;
    const viewState = {};
    const render = () => {
      resources.choices(sessionProject, catalog, selected, preferred, (next, missing) => {
        selected = next;
        const saved = resources.byRef(previous?.selection || []);
        const invalid = missing.some(item => !resources.subset(item, saved.get(item.ref)));
        create.disabled = invalid;
        hint.classList.toggle('error', invalid);
        manage.hidden = !identity.identity.admin;
        hint.textContent = invalid ? '有选择已失效，请移除后再保存。' :
          missing.length ? '原选择中有不可用项，可保留或移除。' :
          catalog.capabilities.length ? (previous ? '仅影响本会话，从下次运行生效。' :
            '可多选，也可留空。之后可以在对话中调整。') :
            '暂无可用能力，仍可直接对话。';
      }, viewState);
    };
    async function load({automatic = false} = {}) {
      const version = ++catalogVersion;
      // Follow changed Agent defaults only while the new Session is untouched.
      // Existing Sessions and explicit draft selections keep their own choices.
      const followDefaults = !viewState.touched && !draft && !(editing && originalThread) && (!selected || resources.equal(selected, preferred));
      const keep = !followDefaults && selected;
      catalog = undefined;
      create.disabled = true;
      access.disabled = true;
      manage.hidden = retry.hidden = true;
      sessionProject.replaceChildren();
      hint.classList.remove('error');
      hint.textContent = '正在读取可用外部能力…';
      try {
        const [fresh, options] = await Promise.all([
          request(identity, 'agents/' + pathId(agent.id), {signal}), readCatalog(identity, agent, signal),
        ]);
        if (!current() || version !== catalogVersion) return;
        catalog = options;
        el('new-session-agent').replaceChildren(agentAvatar(fresh), fresh.name || fresh.id);
        preferred = resources.defaults(fresh);
        previous = editing && originalThread ? resources.selected(originalThread.session) : undefined;
        selected = keep || previous || draft || preferred;
        // Explicit creation offers the available workspaces before binding a
        // Session. Sending an existing draft never needs a second confirmation.
        if (automatic && !showPicker && (sendFirstMessage || !catalog.capabilities.length)) {
          const missing = resources.missing(catalog, selected);
          if (!missing.length) {
            return {selection:selected, inherit:!draft};
          }
        }
        render();
      } catch (e) {
        if (!current()) return;
        hint.classList.add('error');
        hint.textContent = '读取失败，请重试。' + e.message;
        retry.hidden = false;
      } finally {
        if (current() && version === catalogVersion) access.disabled = false;
      }
    }
    async function editAgentAccess() {
      access.disabled = true;
      try {
        await desk.configureAgent(agent.id, {
          initial:'workspaces', signal, canOpen: () => current() && sessionDialog.open,
          onSaved: () => current() && sessionDialog.open && load(),
        });
      } catch (e) {
        if (!current()) return;
        hint.classList.add('error');
        hint.textContent = '无法读取 Agent 的外部能力。' + e.message;
      } finally {
        if (current()) access.disabled = false;
      }
    }
    async function refreshChoices() {
      try {
        if (!catalog || document.hidden) return;
        const version = catalogVersion;
        const options = await readCatalog(identity, agent, signal);
        if (!current() || !sessionDialog.open || version !== catalogVersion || JSON.stringify(options) === JSON.stringify(catalog)) return;
        catalog = options;
        render();
      } catch {
        // Keep the last good list during brief failures. Saving rechecks access.
      } finally {
        if (current() && sessionDialog.open) poll = setTimeout(refreshChoices, 5000);
      }
    }
    try {
      if (!editing) {
        if (source) source.preparing = true;
        updateControls();
        let choice;
        try { choice = await load({automatic:true}); }
        finally {
          if (source) source.preparing = false;
          if (workspace === source) updateControls();
        }
        if (!current()) return;
        if (choice) return choice;
      }
      el('new-session-title').textContent = editing ?
        (originalThread ? '本会话的外部能力' : '新会话的外部能力') : '新建会话';
      el('new-session-agent').replaceChildren(agentAvatar(agent), agent.name || agent.id);
      create.textContent = editing ? '保存' : !sendFirstMessage ? '创建' : prompt.value.trim() ? '创建并发送' : '创建并运行';
      sessionDialog.returnValue = '';
      retry.addEventListener('click', load, {signal});
      access.addEventListener('click', editAgentAccess, {signal});
      const closed = new Promise(resolve => sessionDialog.addEventListener('close', resolve, {once:true}));
      if (editing) load();
      sessionDialog.showModal();
      poll = setTimeout(refreshChoices, 5000);
      await closed;
      if (!current()) return;
      if (sessionDialog.returnValue === 'manage' && !manage.hidden)
        desk.open('workspaces', undefined, {root:true, agentId:agent.id});
      if (sessionDialog.returnValue === 'create' && !create.disabled)
        return {selection:selected, inherit:!viewState.touched && !editing && !draft && resources.equal(selected, preferred)};
    } finally {
      // Refresh the visible names and availability even if the user cancelled.
      // Never apply unsaved checkbox changes to the conversation.
      if (current() && catalog && workspace === source && source?.agent.id === agent.id) {
        source.projectRequest++;
        Object.assign(source, catalog);
        renderProjectPicker(source);
      }
      clearTimeout(poll);
      controller.abort();
    }
  }

  async function newChat(agentId = currentAgent(), {sendFirstMessage = false, showPicker = false} = {}) {
    drawer(false);
    if (!account) return showChat();
    if (!agentId) return showAgentForm();
    const agent = account.chatAgents.find(a => a.id === agentId);
    if (!agent || sessionDialog.open || workspace?.preparing || workspace?.creating) return;
    const before = navigationVersion;
    const choice = await chooseProject(agent, {sendFirstMessage, showPicker});
    if (!choice || before !== navigationVersion) return;
    const version = ++navigationVersion;
    const fromDesk = !el('desk-panel').hidden && location.hash;
    const switching = workspace?.agent.id !== agentId || !workspace.listed;
    const w = switching ? await openAgent(agentId, null, true) : workspace;
    if (version !== navigationVersion || !w || w !== workspace || !w.listed || (fromDesk && location.hash !== fromDesk)) return;
    desk.close({ silent: true });
    // Replace the intermediate blank Agent view so Back returns to the previous conversation.
    await createSession(choice, sendFirstMessage, switching && !fromDesk);
  }

  function restoreLocation(params = new URLSearchParams(location.hash.slice(1))) {
    sessionDialog.close('');
    if (!account) return;
    if (account.identity.chat_enabled && !params.toString()) return desk.inbox.resume();
    const section = params.get('view') || 'chat';
    if (section === 'chat') {
      return showChat({agentId: params.get('agent'), sessionId: params.get('session'), fromLocation: true});
    }
    return desk.open(section, params.get('id') || undefined, { root: true, fromLocation: true });
  }

  window.addEventListener('hashchange', () => restoreLocation());
  document.querySelector('.skip-link').addEventListener('click', event => {
    event.preventDefault();
    el('main-content').focus();
  });

  function replyActions(t, item, text, cursor) {
    const bar = element('div','reply-actions');
    const copy = window.LoomText.copyButton(text, '复制回复原文');
    copy.classList.add('reply-action');
    bar.append(copy);
    if (item.run_id) {
      const inspect = element('button','reply-action','查看本轮');
      inspect.type='button';
      inspect.addEventListener('click',()=>desk.open('runs',item.run_id));
      bar.append(inspect);
    }
    const branch = element('button','reply-action','从此处分支');
    branch.type='button';
    branch.title='保留截至这条回复的历史，另开会话';
    let key;
    branch.addEventListener('click',async () => {
      if (thread !== t || branch.disabled) return;
      key ||= uid();
      branch.disabled = true;
      try {
        const session = await request(account,'sessions/'+pathId(t.session.id)+'/branches',{
          body:{at:cursor, idempotency_key:key, title:(sessionTitle(t.session) || '会话')+' · 分支'},
        });
        if (thread !== t) return;
        workspace.sessions = [session,...workspace.sessions.filter(s=>s.id!==session.id)];
        await openThread(session);
        if (thread?.session.id === session.id) prompt.focus();
      } catch(e) {
        if (thread === t) setStatus(e.message,'error');
      } finally {
        branch.disabled=false;
      }
    });
    bar.append(branch);
    return bar;
  }

  function nearBottom() {
    return scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 48;
  }

  function settleViewport(t) {
    if (thread !== t || !scroll.clientHeight) return;
    if (t.following) scroll.scrollTop = scroll.scrollHeight;
    else if (t.restoreTop != null) scroll.scrollTop = t.restoreTop;
    t.restoreTop = null;
    jump.hidden = nearBottom();
  }
  scroll.addEventListener('scroll', () => {
    if (!thread?.loaded || !scroll.clientHeight) return;
    thread.following = nearBottom();
    jump.hidden = thread.following;
  }, {passive:true});
  jump.addEventListener('click', () => {
    if (!thread) return;
    thread.following = true;
    settleViewport(thread);
  });

  function workGroup(runId) {
    const node = element('details', 'work-trace');
    const head = element('summary', 'work-heading');
    const title = element('span','work-title');
    const names = element('span','work-names');
    head.append(title,names);
    const list = element('div','work-steps');
    node.append(head,list);
    if (runId) {
      const inspect = element('button', 'work-inspect', '查看此次运行');
      inspect.type='button';
      inspect.addEventListener('click',()=>desk.open('runs',runId));
      node.append(inspect);
    }
    return {node, title, names, list, runId, entries: new Map()};
  }

  function recordWork(t, fragment, item, text) {
    if (!t.work || t.work.runId !== item.run_id) {
      t.work = workGroup(item.run_id);
      fragment.append(t.work.node);
    }
    const group = t.work;
    const key = item.tool_call_id || item.event_id || String(group.entries.size);
    const name = resources.toolLabel(item);
    group.entries.set(key,name);
    group.title.textContent = '调用了 ' + group.entries.size + ' 个工具';
    group.names.textContent = [...new Set(group.entries.values())].join('、');
    group.list.append(toolResult(t,item,text,name));
    if (item.status === 'failed') group.node.dataset.failed = 'true';
  }

  function toolResult(t, item, text, name) {
    const details = element('details', 'work-step');
    const summary = element('summary', 'message-label');
    const args = element('div', 'message-content');
    const status = {completed: '已完成', failed: '失败', cancelled: '已取消', accepted: '已受理'};
    const describe = (title, state) => {
      summary.textContent = title
        + (state ? ' · ' + (status[state] || state) : '');
    };
    describe(name, item.status);
    details.append(summary,args);
    if (item.tool_call_id) {
      const inspect = element('button', 'desk-button', '查看工具调用');
      inspect.type = 'button';
      inspect.addEventListener('click', () => desk.open('toolcall', item.tool_call_id));
      details.append(inspect);
    }
    const blocks=item.content?.content||[];
    const images=Array.isArray(blocks)?blocks.map(desk.imageBlock).filter(Boolean):[];
    if (images.length) details.append(...images);
    const payload = item.content?.structuredContent;
    const parts = Array.isArray(blocks) ? blocks.filter(p => p?.type==='text' && typeof p.text==='string') : [];
    if (!images.length || parts.length || typeof payload?.text==='string') {
      const result = element('pre', 'work-result');
      details.append(result);
      details.addEventListener('toggle', () => {
        if (!details.open || result.hasChildNodes()) return;
        if (typeof payload?.text==='string') result.textContent=payload.text;
        else if (payload!=null) result.textContent=JSON.stringify(payload,null,2);
        else if (parts.length) result.textContent=parts.map(p => p.text).join('\n');
        else result.textContent=text;
      });
    }
    if (images.length || parts.length || payload!=null) {
      const raw=element('details','desk-data');
      raw.append(element('summary','','查看原始结果'));
      raw.addEventListener('toggle',()=>{
        if(raw.open && raw.childElementCount===1) raw.append(element('pre','',JSON.stringify(item.content,null,2)));
      });
      details.append(raw);
    }
    let loading = false;
    details.addEventListener('toggle', async () => {
      if (!details.open || loading || !item.tool_call_id || t !== thread) return;
      loading = true;
      args.textContent = '正在读取调用详情…';
      try {
        const call = await request(account, 'tool-calls/' + pathId(item.tool_call_id), {signal: t.controller.signal});
        if (t !== thread) return;
        describe(resources.toolLabel(call), call.status);
        args.textContent = '调用参数\n' + JSON.stringify(call.arguments ?? {}, null, 2);
      } catch (e) {
        if (t === thread) args.textContent = '无法读取调用详情。' + e.message;
        loading = false;
      }
    });
    return details;
  }

  function timeMarker(t, seconds) {
    if (!Number.isFinite(seconds)) return null;
    const date = new Date(seconds * 1000);
    if (!Number.isFinite(date.getTime())) return null;
    const previous = t.lastMessageTime;
    t.lastMessageTime = date;
    if (previous && previous.toDateString() === date.toDateString() && date - previous < 30 * 60 * 1000) return null;
    const marker = element('time', 'chat-timestamp', date.toLocaleString('zh-CN', {
      year:'numeric', month:'short', day:'numeric', hour:'2-digit', minute:'2-digit', hour12:false,
    }));
    marker.dateTime = date.toISOString();
    return marker;
  }

  // Animate the row once, not each Markdown redraw or the committed copy of a stream.
  function revealMessage(t, row, role, runId) {
    if (!t.historyReady || !t.following || !motion.matches || document.hidden || !scroll.clientHeight) return;
    if (role === 'assistant' && runId && t.previewedRun === runId) return;
    row.animate?.([
      {opacity:0, transform:role === 'user' ? 'translateY(8px) scale(.985)' : 'translateY(5px)'},
      {opacity:1, transform:'none'},
    ], {duration:240, easing:'cubic-bezier(.16,1,.3,1)'});
  }

  function isChatImage(part) {
    return part?.type === 'attachment' || part?.type === 'image_url';
  }

  // History can contain both stored attachments and legacy inline image parts.
  // Keep fetching owner-scoped bytes on demand. Never load arbitrary external URLs.
  function imagePreview(t, part) {
    const load = element('button', 'desk-button', '查看图片');
    load.type = 'button';
    load.addEventListener('click', async () => {
      load.disabled = true;
      load.textContent = '正在加载图片…';
      try {
        const image = part.type === 'attachment'
          ? await request(account, 'attachments/' + pathId(part.attachment_id) + '/content', {signal:t.controller.signal})
          : part;
        if (thread !== t) return;
        const url = image?.image_url?.url;
        if (typeof url !== 'string' || !/^data:image\/(png|jpeg|webp|gif);base64,/i.test(url)) {
          load.textContent = '不支持预览此图片';
          return;
        }
        const img = element('img', 'desk-inline-image');
        img.alt = '会话附件';
        img.src = url;
        await img.decode();
        if (thread !== t || !load.isConnected) return;
        load.replaceWith(img);
        settleViewport(t);
      } catch (e) {
        if (thread !== t) return;
        if (e.status === 404) {
          load.textContent = '图片不存在或已失效';
        } else {
          load.textContent = '图片加载失败，点击重试';
          load.disabled = false;
        }
      }
    });
    return load;
  }

  function showHistory(t, items) {
    const fragment = document.createDocumentFragment();
    for (let index=t.historyLength; index<items.length; index++) {
      const item=items[index];
      if (item.role === 'user' || item.role === 'control') {
        const marker = timeMarker(t, item.event?.created_at);
        if (marker) fragment.append(marker);
      }
      if (item.role === 'control') {
        const label = item.action === 'continue' ? '继续运行' : '停止运行';
        const row = message('system', '运行控制', item.reason ? label + ' · ' + item.reason : label);
        if (item.run_id) t.runAnchors.set(item.run_id, row);
        fragment.append(row);
        t.work = null;
        continue;
      }
      const binary=item.role==='tool' && Array.isArray(item.content?.content) && item.content.content.some(p=>p.type==='image');
      const withImages = Array.isArray(item.content) && item.content.some(isChatImage);
      const text = withImages ? item.content.filter(p=>p?.type==='text').map(p=>p.text).join('\n') :
        typeof item.content === 'string' ? item.content : binary?'含图像结果':JSON.stringify(item.content ?? '');
      if (item.role === 'tool') {
        recordWork(t,fragment,item,text);
      } else {
        t.work = null;
        const role = item.role === 'user' ? 'user' : item.role === 'assistant' ? 'assistant' : 'system';
        const names = {user: '你', assistant: workspace.agent.name || workspace.agent.id, system: '系统'};
        const row=message(role,names[role],text);
        if (withImages) {
          for (const part of item.content.filter(isChatImage)) row.append(imagePreview(t, part));
        }
        if (role === 'user' || (role === 'assistant' && item.status !== 'progress')) {
          revealMessage(t, row, role, item.run_id);
        }
        if (role === 'assistant' && item.status === 'progress') row.classList.add('message-progress');
        if (item.run_id && (role==='user' || (role==='assistant' && item.status!=='progress'))) t.runAnchors.set(item.run_id,row);
        if (role==='assistant' && (!item.status || item.status==='completed')) {
          row.append(replyActions(t,item,text,index+1));
        }
        fragment.append(row);
      }
    }
    if (fragment.childNodes.length) messages.insertBefore(fragment, t.activity || t.preview || null);
    if (!t.historyReady) {
      t.historyReady = true;
      t.previewedRun = t.active?.id;
    }
    t.historyLength = items.length;
    if (!sessionTitle(t.session)) {
      const first = items.find(i => i.role === 'user');
      const title = typeof first?.content === 'string' ? first.content :
        Array.isArray(first?.content) ? first.content.find(part=>part.type==='text')?.text : '';
      if (title?.trim()) {
        const preview = Array.from(title.trim().replace(/\s+/g, ' ')).slice(0, 48).join('');
        account.titles.set(t.session.id,preview);
        el('thread-title').textContent = preview;
        renderSessions();
      }
    }
    el('empty-state').hidden = !!messages.childElementCount;
    settleViewport(t);
  }

  function clearPreview(t) {
    cancelAnimationFrame(t.paint);
    t.paint = 0;
    t.preview?.remove();
    t.preview = null;
    t.previewText = '';
    t.paintedText = '';
  }

  function schedulePreview(t) {
    if (!t.preview || t.paint || t.paintedText === t.previewText) return;
    t.paint = requestAnimationFrame(() => {
      t.paint = 0;
      if (thread !== t || !t.preview) return;
      const selected=document.getSelection();
      if (selected?.rangeCount && !selected.isCollapsed && selected.getRangeAt(0).intersectsNode(t.preview)) return;
      const body=t.preview.lastChild;
      if (window.LoomText) window.LoomText.render(body,t.previewText);
      else body.textContent=t.previewText;
      t.paintedText=t.previewText;
      settleViewport(t);
    });
  }
  document.addEventListener('selectionchange',()=>{if (thread) schedulePreview(thread);});

  function updateActivity(t, calls) {
    const pending = calls.filter(c => !terminal.has(c.status));
    const signature = JSON.stringify([t.active?.id,t.active?.status,t.question?.question,...pending.map(c=>[c.id,c.status])]);
    if (signature === t.activityKey) return;
    t.activityKey = signature;
    t.activity?.remove();
    t.activity = null;
    if (!t.active) return;
    const block = element('section','work-live');
    const line = element('span','work-live-line');
    const dot = element('span','work-signal');
    dot.setAttribute('aria-hidden','true');
    const current = pending.at(-1);
    if (t.question || current?.status === 'awaiting_approval') dot.classList.add('paused');
    const description = t.question ? '等待你的回答'
      : current?.status === 'awaiting_approval' ? '等待审批'
      : current ? '正在调用 ' + resources.toolLabel(current, )
      : t.active.status === 'running' ? '正在处理' : (runLabels[t.active.status] || t.active.status).replace(/…$/, '');
    line.append(dot,element('span','',description));
    block.append(line);
    function action(label, callback) {
      const button = element('button','work-inspect',label);
      button.type='button';
      button.addEventListener('click',callback);
      block.append(button);
    }
    if (t.question) {
      block.append(element('p','work-question',t.question.question || t.question.arguments?.question || '请补充信息。'));
      action('回答问题',()=>prompt.focus());
    } else if (pending.length) {
      for (const call of pending.filter(c=>c.status==='awaiting_approval')) {
        action(call.install_review ? '查看安装审批 · '+call.install_review.host : '查看审批 · '+resources.toolLabel(call),()=>desk.open('toolcall',call.id));
      }
    }
    if (current?.status !== 'awaiting_approval' && !t.question) action('查看运行',()=>desk.open('runs',t.active.id));
    t.activity = block;
    messages.insertBefore(block,t.preview || null);
  }

  async function readStream(t, run, controller) {
    const after = t.streamCursor ? '?after='+pathId(t.streamCursor) : '';
    const response = await request(account, 'runs/' + pathId(run.id) + '/stream'+after, {stream: true, signal: controller.signal});
    if (!response.body) return;
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    while (true) {
      const {done, value} = await reader.read();
      if (done || t !== thread || controller.signal.aborted) return;
      buffer += decoder.decode(value, {stream: true});
      let boundary;
      while ((boundary = /\r?\n\r?\n/.exec(buffer))) {
        const block = buffer.slice(0, boundary.index);
        buffer = buffer.slice(boundary.index + boundary[0].length);
        const type = /^event: *([^\r\n]+)/m.exec(block)?.[1];
        const data = /^data: *(.*)$/m.exec(block)?.[1];
        if (!type || !data) continue;
        const event = JSON.parse(data);
        const cursor = /^id: *([^\r\n]+)/m.exec(block)?.[1];
        if (cursor) t.streamCursor = cursor;
        if (type === 'run_end') { refresh(t); return; }
        if (type === 'attempt_started') {
          t.streamAttempt = event.attempt_id;
          clearPreview(t);
        } else if (event.attempt_id === t.streamAttempt && type === 'attempt_discarded') {
          clearPreview(t);
        } else if (event.attempt_id === t.streamAttempt && type === 'text_delta') {
          if (!t.preview) {
            t.preview = message('assistant', '正在回复', '');
            messages.append(t.preview);
            revealMessage(t, t.preview, 'assistant', run.id);
            t.previewedRun = run.id;
            el('empty-state').hidden = true;
          }
          t.previewText += event.text;
          schedulePreview(t);
        }
      }
    }
  }

  function watchRun(t, run) {
    if (t.feedId !== run?.id) {
      t.feed?.abort();
      t.feed = null;
      clearPreview(t);
      t.feedId = run?.id;
      t.streamAttempt = null;
      t.streamCursor = null;
    }
    if (run && !t.feed && t.streamCursor !== 'end') {
      const controller = new AbortController();
      t.feed = controller;
      readStream(t, run, controller).catch(() => {}).finally(() => {
        controller.abort();
        if (t.feed === controller) t.feed = null;
      });
    }
  }

  function displayRunUsage(t, runs) {
    for (const run of runs) {
      const parent=t.active?.id===run.run_id && t.activity ? t.activity : t.runAnchors.get(run.run_id);
      if (!parent) continue;
      let badge=t.runBadges.get(run.run_id);
      if(!badge){badge=document.createElement('span');t.runBadges.set(run.run_id,badge);}
      window.LoomUsage.renderRunBadge(badge,run);
      const bar=parent.querySelector('.reply-actions') || parent;
      if (badge.parentNode!==bar) bar.append(badge);
    }
  }

  async function refreshUsage(t) {
    if(t!==thread) return;
    if(t.usageLoading){t.usageAgain=true;return;}
    t.usageLoading=true;
    try {
      const summary=await request(account,'sessions/'+pathId(t.session.id)+'/usage',{signal:t.controller.signal});
      if(t!==thread || summary.session_id!==t.session.id)return;
      meter.update(summary);
      displayRunUsage(t,summary.runs);
      settleViewport(t);
    } catch {
      if(t===thread) meter.failed();
    } finally {
      t.usageLoading=false;
      if(t===thread && t.usageAgain){t.usageAgain=false;refreshUsage(t);}
    }
  }

  async function refresh(t) {
    if (t !== thread) return;
    if (t.refreshing) { t.again = true; return; }
    t.refreshing = true;
    clearTimeout(t.timer);
    const identity = account;
    const path = 'sessions/' + pathId(t.session.id);
    const options = {signal: t.controller.signal};
    const writes = t.writes;
    try {
      // Read committed history after the run snapshot, including its final answer.
      const runs = await request(identity, path + '/runs', options);
      const items = await request(identity, path + '/context/items', options);
      if (thread !== t || writes !== t.writes) return;
      const active = runs.filter(r => !terminal.has(r.status)).at(-1);
      const calls = active ? await request(identity, 'runs/' + pathId(active.id) + '/tool-calls', options) : [];
      if (thread !== t || writes !== t.writes) return;
      const activityChanged = t.active?.id !== active?.id || t.active?.tool_directory_revision !== active?.tool_directory_revision;
      t.active = active;
      if (activityChanged) renderProjectPicker(workspace);
      t.question = calls.find(c => c.tool_id === 'ask_user' && c.status === 'awaiting_input');
      watchRun(t, active);
      updateActivity(t, calls);
      updateConversationPreview(items, t.historyLength);
      showHistory(t, items);
      refreshUsage(t);
      const final = items.at(-1);
      const reply = final?.role==='assistant' ? final.run_id : null;
      if (active || reply !== t.reply) clearSuggestion(t);
      t.reply = reply;
      if (active) t.observedRun = active.id;
      t.loaded = true;
      t.failures = 0;
      const pending = identity.pending.get(t.session.id);
      const control = identity.controls.get(t.session.id);
      const last = runs.at(-1);
      t.lastRunId = last?.id;
      if (last && terminal.has(last.status) && t.finishedRun !== last.id) {
        t.finishedRun = last.id;
        loadHints(workspace);
        // Loading a completed transcript must not start a new model call.
        if (!active && last.status === 'completed' && last.id === reply && t.observedRun === reply) {
          requestSuggestion(t, true);
        }
      }
      if (control?.error) setStatus(control.error, 'error');
      else if (control?.busy) setStatus(control.action === 'stop' ? '正在停止…' : '正在继续运行…');
      else if (pending?.error) setStatus(pending.error, 'error');
      else if (pending?.busy) setStatus('正在发送…');
      else if (active) setStatus();
      else if (last?.status === 'failed') setStatus('运行失败。' + (last.error || last.stop_reason || ''), 'error');
      else if (last?.status === 'cancelled') setStatus('运行已取消。');
      else setStatus();
      if (active) t.timer = setTimeout(() => refresh(t), active.status === 'waiting' ? 4000 : 2200);
    } catch (e) {
      if (thread !== t) return;
      t.failures++;
      meter.failed();
      setStatus(t.failures < 4 ? '读取会话失败，正在重试。' + e.message : '读取失败，请重新选择这个会话。' + e.message, 'error');
      if (t.failures < 4) t.timer = setTimeout(() => refresh(t), 1200 * t.failures);
    } finally {
      t.refreshing = false;
      if (thread === t) {
        updateControls();
        if (t.again) { t.again = false; refresh(t); }
      }
    }
  }

  async function send() {
    if (el('send').disabled) return;
    if (!thread) { await newChat(workspace.agent.id, {sendFirstMessage:true}); return; }
    const identity = account;
    const t = thread;
    const sid = t.session.id;
    const text = prompt.value.trim();
    if (!text) { await controlRun('continue'); return; }
    const options = extras();
    const imageId = options?.attachment?.id || null;
    const objective = options?.goal && !t.active ? text : null;
    let submission = identity.pending.get(sid);
    if (!submission || submission.text !== text || submission.imageId!==imageId || submission.objective!==objective) {
      const action = t.active ? {action: 'add_input', run_id: t.active.id} : {action: 'start_run'};
      if (t.question) action.question_id = t.question.id;
      if(objective)action.goal={objective};
      submission = {text, imageId, objective, key: uid(), delivery: {target: {session_id: sid}, ...action}};
      identity.pending.set(sid, submission);
    }
    submission.busy = true;
    clearSuggestion(t);
    t.following = true;
    submission.error = '';
    updateControls();
    setStatus('正在发送…');
    try {
      if (!submission.eventId) {
        const content=imageId?[{type:'text',text},{type:'attachment',attachment_id:imageId}]:text;
        const event = await request(identity, 'events', {body: {content}, key: 'event-' + submission.key});
        submission.eventId = event.id;
      }
      const delivered = await request(identity, 'events/' + pathId(submission.eventId) + '/deliveries', {body: submission.delivery, key: 'delivery-' + submission.key});
      identity.pending.delete(sid);
      if (terminal.has(delivered.run_status)) {
        if (identity === account && thread?.session.id === sid) {
          await refresh(thread);
          if (identity === account && thread?.session.id === sid) setStatus('该轮已结束，草稿已保留。再次发送可开始新一轮。');
        }
        return;
      }
      identity.drafts.delete(sid);
      identity.controls.delete(sid);
      identity.extras.delete('session:'+sid);
      if (identity === account && thread?.session.id === sid) {
        if (motion.matches && !document.hidden) {
          // UI Moments · Paper Plane. Only acknowledged deliveries take flight.
          el('send').querySelector('.send-plane').animate?.([
            {transform:'none', opacity:1},
            {transform:'translate(-3px, 2px) rotate(8deg)', opacity:1, offset:.2},
            {transform:'translate(25px, -21px) rotate(-14deg) scale(.55)', opacity:0, offset:.66},
            {transform:'translate(-5px, 4px) scale(.8)', opacity:0, offset:.67},
            {transform:'none', opacity:1},
          ], {duration:460, easing:'cubic-bezier(.38,0,.25,1)'});
        }
        prompt.value = '';
        thread.observedRun = delivered.run_id;
        thread.loaded = false;
        thread.writes++;
        await refresh(thread);
      }
    } catch (e) {
      submission.error = '发送失败。可再次发送以重试。' + e.message;
      if (identity === account && thread?.session.id === sid) setStatus(submission.error, 'error');
    } finally {
      submission.busy = false;
      if (identity === account) updateControls();
    }
  }

  async function controlRun(action) {
    const t = thread, who = account;
    if (!t || !who) return;
    const sid = t.session.id;
    const run = t.active?.id;
    if ((action === 'stop') !== !!run) return;
    let control = who.controls.get(sid);
    if (control?.busy || who.pending.get(sid)?.busy) return;
    if (control?.action !== action || control.run !== run) {
      control = {action, run, previousRun: t.lastRunId ?? null, key: 'control-' + uid()};
      who.controls.set(sid, control);
    }
    control.busy = true;
    clearSuggestion(t);
    control.error = '';
    t.following = true;
    setStatus(action === 'stop' ? '正在停止…' : '正在继续运行…');
    updateControls();
    try {
      const result = await request(who, 'sessions/' + pathId(sid) + '/control', {
        body: action === 'stop' ? {action, run_id: run} : {action, expected_previous_run_id: control.previousRun},
        key: control.key,
      });
      who.controls.delete(sid);
      if (account === who && thread?.session.id === sid) {
        if (action === 'continue') thread.observedRun = result.run_id;
        thread.loaded = false;
        thread.writes++;
        await refresh(thread);
      }
    } catch(e) {
      if (e.status === 409) {
        who.controls.delete(sid);
        if (account === who && thread?.session.id === sid) {
          const current = thread;
          await refresh(current);
          if (thread === current) setStatus('会话状态已变化，请查看最新进展后再操作。');
        }
        return;
      }
      control.error = (action === 'stop' ? '停止失败。' : '继续运行失败。') + '可以重试。' + e.message;
      if (account === who && thread?.session.id === sid) setStatus(control.error, 'error');
    } finally {
      control.busy = false;
      if (account === who) updateControls();
    }
  }

  stop.addEventListener('click', () => controlRun('stop'));

  // Only the browser carries the HttpOnly cookie. This marker pins calls to the
  // login under which the tab loaded its Agent, Session and drafts.
  async function deviceLogin(method, marker, signal, token) {
    const headers = {'X-Loom-WebUI': marker};
    if (token) headers.Authorization = 'Bearer ' + token;
    const res = await fetch('/api/webui/session', {
      method, headers, signal, mode: 'same-origin', credentials: 'same-origin', redirect: 'error', cache: 'no-store',
    });
    if (!res.ok) throw Error('无法更新设备登录状态，请重试。');
    return (await res.json()).session;
  }

  function cancelLogin() {
    login?.controller.abort();
    login = null;
    el('credential-save').disabled = false;
  }

  async function connectAccount({token, session, persist = false}) {
    cancelLogin();
    const candidate = {token, session, restoring: !!session, controller: new AbortController(), drafts: new Map(), emptyDrafts: new Map(),
      pending: new Map(), controls: new Map(), extras:new Map(), reading:new Map(), titles:new Map(),
      lastSessions:new Map(), agentPreviews:new Map()};
    login = candidate;
    credentialsError();
    el('credential-save').disabled = true;
    try {
      const [agents, identity, spec] = await Promise.all(
        ['agents', 'identity', 'openapi.json'].map(path => readLoginData(candidate, path))
      );
      candidate.agents = agents;
      candidate.identity = identity;
      if (login !== candidate) return;
      if (persist) {
        const signal = candidate.controller.signal;
        const saved = await deviceLogin('POST', 'connect', signal, token);
        if (await deviceLogin('GET', 'restore', signal) !== saved) {
          throw Error('浏览器未保存登录状态。请允许本站使用 Cookie，或取消勾选保持登录。');
        }
        candidate.session = saved;
        delete candidate.token;
      } else if (token && window.isSecureContext) {
        // Switching to a page-only login must also forget any previous account.
        const signal = candidate.controller.signal;
        const oldSession = await deviceLogin('GET', 'restore', signal);
        if (oldSession) await deviceLogin('DELETE', oldSession, signal);
      }
      if (login !== candidate) return;
      const preferred = new URLSearchParams(location.hash.slice(1));
      disconnect(true);
      const old = disconnectedDrafts;
      let chatDrafts;
      if (old && old.identity.owner === identity.owner && old.identity.subject === identity.subject
          && old.identity.admin === identity.admin) {
        for (const field of ['drafts','emptyDrafts','reading','titles','lastSessions','pending','controls']) candidate[field]=old[field];
        chatDrafts=old.chatDrafts;
        for (const [key,options] of old.extras) {
          candidate.extras.set(key, {attachment:options.attachment,goal:options.goal});
        }
      }
      disconnectedDrafts=null;
      account = candidate;
      desk.connect(identity,spec,chatDrafts);
      login = null;
      if (token) logins?.postMessage('changed');
      dialog.close();
      renderAgents();
      restoreLocation(preferred);
    } catch (e) {
      if (login === candidate) {
        cancelLogin();
        if (session) showCredentials();
        credentialsError(e.message);
      }
    } finally {
      if (!login || login === candidate) el('credential-save').disabled = false;
    }
  }

  async function restoreLogin() {
    if (!window.isSecureContext || login || account?.token) return;
    const current = account;
    let session;
    try {
      session = await deviceLogin('GET', 'restore');
    } catch {
      if (!account && !login && !dialog.open) setStatus('暂时无法恢复登录，请检查网络后刷新。', 'error');
      return;
    }
    if (login || account !== current || session === current?.session) return;
    if (current) disconnect();
    if (session && !dialog.open) await connectAccount({session});
  }

  el('credential-form').addEventListener('submit', event => {
    event.preventDefault();
    const token = el('token-input').value.trim();
    if (!token) { credentialsError('请输入 Bearer 令牌。'); return; }
    connectAccount({token, persist: remember.checked});
  });

  dialog.addEventListener('close', () => {
    cancelLogin();
    el('token-input').value = '';
    credentialsError();
  });
  el('credential-close').addEventListener('click', () => dialog.close());
  el('connection-button').addEventListener('click', showCredentials);
  el('logout').addEventListener('click', async () => {
    const current = account;
    cancelLogin();
    el('logout').disabled = el('credential-save').disabled = true;
    try {
      if (current?.session) {
        await deviceLogin('DELETE', current.session);
        logins?.postMessage('changed');
      }
      if (account === current) {
        disconnect();
        dialog.close();
      }
    } catch {
      credentialsError('未能断开设备登录，请检查网络后重试。');
    } finally {
      el('logout').disabled = el('credential-save').disabled = false;
    }
  });
  logins?.addEventListener('message', restoreLogin);
  window.addEventListener('pageshow', e => { if (e.persisted) restoreLogin(); });
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible' && account?.session) restoreLogin();
  });
  el('new-agent').addEventListener('click', () => showAgentForm());
  el('thread-avatar-button').addEventListener('click', () => {
    if (workspace) configureAgent(workspace.agent.id);
  });
  agentForm.addEventListener('submit', saveAgentForm);
  agentForm.addEventListener('input', updateAgentForm);
  agentDialog.addEventListener('cancel', event => { if (account?.creating) event.preventDefault(); });
  el('new-agent-close').addEventListener('click', () => agentDialog.close());
  el('new-agent-cancel').addEventListener('click', () => agentDialog.close());
  el('new-session-close').addEventListener('click', () => sessionDialog.close(''));
  el('new-session-cancel').addEventListener('click', () => sessionDialog.close(''));
  el('new-session-manage').addEventListener('click', () => sessionDialog.close('manage'));
  el('settings-button').addEventListener('click', () => desk.open('overview', undefined, { root: true }));
  el('empty-action').addEventListener('click', () => {
    if (!account) showCredentials();
    else if (!workspace) showAgentForm();
    else if (workspace.listFailed) openAgent(workspace.agent.id, workspace.preferredSession);
    else newChat();
  });
  el('sidebar-toggle').addEventListener('click', () => drawer(!document.body.classList.contains('sidebar-open')));
  el('sidebar-close').addEventListener('click', () => drawer(false));
  el('sidebar-scrim').addEventListener('click', () => drawer(false));
  mobile.addEventListener('change', () => drawer(document.body.classList.contains('sidebar-open')));
  document.addEventListener('keydown', e => { if (e.key === 'Escape') drawer(false); });
  prompt.addEventListener('input', () => {
    if (thread) clearSuggestion(thread);
    if (thread) account.drafts.set(thread.session.id, prompt.value);
    else if (workspace) account.emptyDrafts.set(workspace.agent.id, prompt.value);
    updateControls();
  });
  prompt.addEventListener('keydown', e => {
    if (thread?.suggestion && canSuggest(thread) && !e.isComposing && e.keyCode !== 229 &&
        !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
      if (e.key === 'Tab') {
        e.preventDefault();
        acceptSuggestion();
        return;
      }
      if (e.key === 'Escape') {
        clearSuggestion(thread);
        updateControls();
        return;
      }
    }
    if (e.key === 'Enter' && !e.isComposing && e.keyCode !== 229 && !e.shiftKey) {
      e.preventDefault();
      if (prompt.value.trim()) send();
    }
  });
  el('composer').addEventListener('submit', e => { e.preventDefault(); send(); });
  el('send').addEventListener('click', e => { if (e.detail > 1) e.preventDefault(); });
  el('session-details').addEventListener('click',()=>thread && desk.open('session',thread.session.id));
  el('goal-toggle').addEventListener('click',()=>{const o=extras(true);if(o){o.goal=!o.goal;updateControls();}});
  el('attach-image').addEventListener('click',()=>el('image-picker').click());
  el('image-picker').addEventListener('change',async event=>{
    const file=event.target.files[0], o=extras(true), who=account;
    event.target.value='';
    if(!file || !o)return;
    if(file.size>8*1024*1024){setStatus('图片超过 8 MiB','error');return;}
    if (thread) clearSuggestion(thread);
    const ticket=(o.uploadTicket||0)+1;
    o.uploadTicket=ticket;
    o.uploading=true;updateControls();
    try{
      setStatus('正在准备图片…');
      const encoded=await new Promise((ok,fail)=>{const r=new FileReader();r.onload=()=>ok(r.result.split(',')[1]);r.onerror=()=>fail(Error('图片读取失败'));r.readAsDataURL(file);});
      const a=await request(who,'attachments',{body:{mime_type:file.type,data:encoded}});
      if(o.uploadTicket===ticket)o.attachment={id:a.id,name:file.name};
      if(extras()===o){setStatus();updateControls();}
    }catch(e){if(extras()===o)setStatus(e.message,'error');}
    finally{if(o.uploadTicket===ticket){o.uploading=false;if(extras()===o)updateControls();}}
  });
  function canSuggest(t) {
    const o = extras();
    return t && thread === t && t.loaded && t.reply && !t.active && !t.savingWorkspace &&
      !account.pending.get(t.session.id)?.busy && !account.controls.get(t.session.id)?.busy &&
      !prompt.value && !o?.attachment && !o?.uploading;
  }

  function clearSuggestion(t) {
    t.suggestion = '';
    t.suggesting = t.accepting = null;
  }

  async function requestSuggestion(t, automatic = false) {
    if (!canSuggest(t) || t.suggesting || t.suggestion) return;
    const ticket = {expected_version: t.historyLength, after_reply_id: t.reply};
    if (automatic) ticket.automatic = true;
    t.suggesting = ticket;
    updateControls();
    try{
      const r = await request(account, 'sessions/' + pathId(t.session.id) + '/suggestions',
        {body: ticket, signal: t.controller.signal});
      if (t.suggesting !== ticket || !canSuggest(t) || t.reply !== ticket.after_reply_id ||
          t.historyLength !== ticket.expected_version) return;
      if (r.based_on_version === t.historyLength && typeof r.suggestion === 'string' && r.suggestion.trim()) {
        t.suggestion = r.suggestion;
      } else if (!automatic) setStatus('当前没有可用的推荐草稿。');
    } catch (e) {
      if (!automatic && thread === t && t.suggesting === ticket) setStatus(e.message, 'error');
    } finally {
      if (t.suggesting === ticket) t.suggesting = null;
      if (thread === t) { updateControls(); refreshUsage(t); }
    }
  }

  async function acceptSuggestion() {
    const t = thread, suggestion = t?.suggestion, version = t?.historyLength;
    if (!suggestion || !canSuggest(t) || t.accepting) return;
    const ticket = t.accepting = {};
    updateControls();
    try {
      const latest = await request(account, 'sessions/' + pathId(t.session.id), {signal: t.controller.signal});
      if (t.accepting !== ticket || !canSuggest(t)) return;
      t.suggestion = '';
      if (latest.version !== version || t.historyLength !== version) {
        await refresh(t);
        if (thread === t) setStatus('会话已更新，请重新生成推荐。');
        return;
      }
      prompt.value = suggestion;
      prompt.dispatchEvent(new Event('input'));
      prompt.focus();
      prompt.setSelectionRange(suggestion.length, suggestion.length);
    } catch (e) {
      if (thread === t && t.accepting === ticket) setStatus(e.message, 'error');
    } finally {
      if (t.accepting === ticket) t.accepting = null;
      if (thread === t) updateControls();
    }
  }
  el('suggest-next').addEventListener('click', () => requestSuggestion(thread));
  el('suggested-draft').addEventListener('click', acceptSuggestion);
  drawer(false);
  updateControls();
  restoreLogin().then(() => {
    if (!account && !login && !dialog.open && new URLSearchParams(location.hash.slice(1)).get('view') === 'oi') showCredentials();
  });
})();
