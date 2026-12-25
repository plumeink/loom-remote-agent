// The recents list combines the signed-in user's Chat scopes and RA work sessions.
// Message bodies and drafts stay in memory. Only local read positions and room IDs persist.
window.createChatRail = function createChatRail(client, node, {show, drafts, dialog}) {
  const el = id => document.getElementById(id);
  const list = el('chat-recents'), nav = el('chat-nav'), state = el('chat-state');
  const same = (a,b) => a?.issuer === b?.issuer && a?.subject === b?.subject;
  const actorKey = a => JSON.stringify([a.issuer,a.subject]);
  const work = new Map(), positions = new Map(), rows = new Map();
  let identity, scope, data, controller, timer, pending, queued, lastAgents, generation = 0;
  let saved, observe;
  let entries = [], previous = '';
  const active = () => !!controller && !controller.signal.aborted;
  const store = (name,value) => {
    if (!data) return;
    try {
      const k = 'loom.chat:' + actorKey(data.me) + ':' + name;
      if (value === undefined) return sessionStorage.getItem(k);
      sessionStorage.setItem(k,String(value));
    } catch { /* Private storage may be disabled. */ }
  };
  const mark = (id,n) => {
    if (!id || !n || (positions.get(id) || 0) >= n) return;
    positions.set(id,n);
    store(id,n);
  };
  function tab(agents) {
    document.body.classList.toggle('lc-agents',agents);
    el('chat-inbox').setAttribute('aria-pressed',String(!agents));
    el('chat-work').setAttribute('aria-pressed',String(agents));
  }
  el('chat-work').onclick = () => tab(true);
  el('chat-inbox').onclick = () => tab(false);
  const newGroup = () => dialog('group');
  el('chat-new-group').onclick = newGroup;
  el('chat-rules').onclick = () => dialog('rules');

  function personDirectory(d) {
    const people = new Map(d.agents.map(a=>[actorKey(a.actor),a]));
    const names = new Map(), agents = new Map(client.listAgents().map(a=>[a.id,a]));
    const nameOf = a => a.name || a.agent_id;
    d.agents.forEach(a=>names.set(nameOf(a), (names.get(nameOf(a)) || 0)+1));
    const agentFor = actor => people.get(actorKey(actor));
    const label = a => {
      if (same(a,d.me)) return '我';
      const agent = agentFor(a);
      if (!agent) return a.subject + ' · ' + a.issuer;
      return nameOf(agent) + (names.get(nameOf(agent))>1?' · '+agent.agent_id:'');
    };
    const avatar = a => {
      const person = agentFor(a);
      if (person) return client.agentAvatar(agents.get(person.agent_id) || {id:person.agent_id});
      if (!same(a,d.me)) return node('span','lc-person',a.subject.slice(0,1));
      const me = node('span','lc-person');
      me.append(node('span','icon icon-account'));
      return me;
    };
    const others = s => s.members.map(m=>m.actor).filter(a=>!same(a,d.me));
    const title = s => s.kind==='group' ? s.title : others(s).map(label).join('、');
    function faces(s) {
      const people = others(s);
      if (s.kind === 'dm' && people.length) return avatar(people[0]);
      const group = node('span','lc-faces');
      group.setAttribute('aria-hidden','true');
      const members = people.length < 3 ? [...people,d.me] : people.slice(0,4);
      group.dataset.count = members.length;
      group.append(...members.map(avatar));
      return group;
    }
    return {nameOf,agentFor,label,avatar,others,title,faces,agents};
  }
  function timeLabel(t) {
    if (!t) return '';
    const time = new Date(t);
    if (!Number.isFinite(time.getTime())) return '';
    const today = new Date();
    if (time.toDateString() === today.toDateString())
      return time.toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
    today.setDate(today.getDate()-1);
    if (time.toDateString() === today.toDateString()) return '昨天';
    return (time.getMonth()+1)+'/'+time.getDate();
  }
  function describe(d) {
    const {title,others,faces,agents,label,agentFor,avatar} = personDirectory(d);
    const contacts = new Map(d.agents.map(a=>[actorKey(a.actor),a]));
    const result = [];
    for (const s of d.scopes) {
      const group = s.kind === 'group';
      const peer = !group && others(s)[0];
      if (peer) contacts.delete(actorKey(peer));
      const id = s.scope_id, last = s.last_message, pos = last?.position || s.last_position || 0;
      const draft = drafts.get(id);
      if (!positions.has(id)) {
        const saved = store(id);
        // On the very first visit pre-existing history has no known unread baseline.
        const initial = saved != null ? Number(saved) : data && previous ? 0 : pos;
        positions.set(id,initial);
        store(id,initial);
      }
      if (last && same(last.author,d.me)) mark(id,pos);
      const text = last && ((group || same(last.author,d.me) ? label(last.author)+'：' : '') + last.preview);
      result.push({
        id, name:title(s), kind:group?'群聊':'私聊', image:()=>faces(s),
        detail: text || (group?others(s).map(label).join('、') || '仅自己':'发起私聊'),
        members:group?others(s).map(label).join(' '):'', agent:peer && agentFor(peer)?.agent_id,
        draft:draft?.body?.trim(), position:pos, unread: Math.max(0,pos-positions.get(id)),
        time:Date.parse(last?.created_at) || 0, selected:scope===id, open:()=>show(id)
      });
    }
    for (const a of contacts.values()) {
      result.push({id:'peer:'+actorKey(a.actor),name:label(a.actor),agent:a.agent_id,kind:'私聊',
        image:()=>avatar(a.actor), detail:'发起私聊',open:()=>direct(a.actor)});
    }
    for (const s of work.values()) {
      const agent=agents.get(s.agent_id);
      if (!agent || s.chat_route || s.owner !== identity.owner) continue;
      result.push({id:'work:'+s.id,kind:'工作会话',name:client.sessionTitle(s) || agent.name || agent.id,
        image:()=>client.agentAvatar(agent),time:s.activity || 1000*(s.updated_at || s.created_at || 0),
        detail:(agent.name || agent.id)+' · '+(s.preview || s.first_user_preview || '工作会话'),
        selected:!document.body.classList.contains('in-desk') && s.id===client.currentSession(),
        open:()=>client.chat(s.agent_id,s.id)});
    }
    const focus = store('last');
    return result.sort((a,b) => {
      // Keep just-created empty rooms close to hand until their first message.
      const score = e => e.time || (e.id===focus && !e.id.startsWith('peer:')?Number.MAX_SAFE_INTEGER:0);
      return score(b)-score(a);
    });
  }

  function paint() {
    if (!data || !active()) return;
    entries = describe(data);
    const alive = new Set(entries.map(e=>e.id));
    for (const [id,row] of rows) if (!alive.has(id)) {row.remove();rows.delete(id);}
    const before = new Map();
    const motion = matchMedia('(prefers-reduced-motion: no-preference)').matches;
    if (motion && list.offsetWidth && rows.size < 100) {
      for (const [id,row] of rows) before.set(id,row.getBoundingClientRect().top);
    }
    let cursor = list.firstElementChild;
    for (const entry of entries) {
      const {id,name,kind,detail,draft,agent,unread,selected} = entry;
      let row = rows.get(id);
      if (!row) {
        row = node('div','lc-recent');
        const b = node('button','lc-open');
        b.type = 'button';
        row.append(b);
        if (agent) {
          const add = node('button','icon-button lc-new-work');
          add.type = 'button';
          add.append(node('span','icon icon-plus'));
          add.onclick = () => client.newChat(agent);
          row.append(add);
        }
        rows.set(id,row);
      }
      row.dataset.kind = kind;
      const b = row.firstElementChild, time = timeLabel(entry.time);
      b.onclick = () => { if (!entry.selected || !scope) entry.open(); else client.closeDrawer(); };
      b.setAttribute('aria-label',kind+' · '+name+(unread?'，有新消息':''));
      if (selected) b.setAttribute('aria-current','page'); else b.removeAttribute('aria-current');
      if (row.children[1]) {
        const action = row.children[1];
        action.title = '为 '+name+' 新建工作会话';
        action.setAttribute('aria-label',action.title);
      }
      const showDraft = selected ? '' : draft;
      const version = JSON.stringify([name,time,detail,entry.members,entry.position,unread,showDraft,lastAgents]);
      if (row.rendered !== version) {
        row.rendered = version;
        const face = node('span','lc-face'), copy = node('span','lc-copy'), head = node('span','lc-row-title');
        face.append(entry.image());
        if (kind==='工作会话') face.append(node('span','lc-work-mark','›_'));
        head.append(node('strong','',name),node('time','',time));
        const preview = node('span','lc-summary');
        if (showDraft) preview.append(node('em','','草稿 '));
        preview.append(node('span','',(showDraft || detail).replace(/\s+/g,' ')));
        if (unread) preview.append(node('i','lc-unread',''));
        copy.append(head,preview);
        b.replaceChildren(face,copy);
        b.title = name+' · '+(showDraft || detail);
      }
      if (row !== cursor) list.insertBefore(row,cursor);
      cursor = row.nextElementSibling;
    }
    if (before.size) for (const [id,y] of before) {
      const row = rows.get(id);
      const delta = y - row.getBoundingClientRect().top;
      if (delta && Math.abs(delta)<list.clientHeight)
        row.animate([{transform:'translateY('+delta+'px)'},{transform:'none'}],{duration:220,easing:'cubic-bezier(.16,1,.3,1)'});
    }
    previous = actorKey(data.me);
    state.textContent = entries.length ? '' : '点击上方 + 创建你的第一位 Agent';
  }
  function refresh(force=false) {
    if (!active()) return Promise.resolve();
    if (pending) {
      if (force) queued=true;
      return pending;
    }
    const {signal} = controller;
    const request = async () => {
      do {
        queued=false;
        const d = await client.request('chat',{signal});
        signal.throwIfAborted();
        if (!d.enabled) {
          const wasOpen=document.body.classList.contains('in-inbox');
          connect(null);
          if (wasOpen) client.showChat();
          return;
        }
        data = d;
        if (saved?.actor===actorKey(d.me)) for (const [id,draft] of saved.items) drafts.set(id,draft);
        saved=null;
        const visible=new Map(d.scopes.map(s=>[s.scope_id,s]));
        for (const [id,draft] of drafts) {
          const s=visible.get(id);
          if (!s) drafts.delete(id);
          else draft.mentions=draft.mentions.filter(a=>s.members.some(m=>same(a,m.actor)));
        }
        paint();
        observe?.(visible.get(scope));
      } while (queued && !signal.aborted);
      return data;
    };
    pending = request().catch(err=>{
      if (!signal.aborted) state.textContent = '聊天列表暂时无法更新，正在重试';
      return null;
    }).finally(()=>{if(!signal.aborted)pending=null;});
    return pending;
  }
  function saveDrafts() {
    if (data) return {actor:actorKey(data.me),items:new Map(drafts)};
    return saved;
  }
  function connect(user,restore) {
    saved=restore;
    observe=null;
    controller?.abort();
    controller=null;
    generation++;
    clearInterval(timer);
    pending = data = scope = null;
    previous = lastAgents = '';
    identity = user;
    work.clear(); positions.clear(); rows.clear(); list.replaceChildren();
    entries=[]; drafts.clear(); state.textContent='';
    document.body.classList.toggle('lc-enabled',!!user);
    nav.hidden = !user;
    tab(false);
    if (!user) return;
    controller=new AbortController();
    const {signal}=controller;
    const poll = () => { if (!document.hidden) refresh(); };
    document.addEventListener('visibilitychange',poll,{signal});
    timer=setInterval(poll,6500);
    // One fetch for all work sessions. Never open each Agent to obtain a title.
    client.request('sessions?include=preview',{signal}).then(sessions=>{
      if (signal.aborted) return;
      for (const s of sessions) if (!work.has(s.id) && !s.chat_route && s.owner===user.owner) work.set(s.id,s);
      paint();
    }).catch(()=>{ /* Individual work sessions can still load independently. */ });
    refresh();
  }
  async function direct(peer) {
    if (!active() || !data) return;
    const seq = ++generation;
    const dm = data.scopes.find(s=>s.kind==='dm' && s.members.some(m=>same(m.actor,peer)));
    if (dm) return show(dm.scope_id);
    const {signal} = controller;
    try {
      const room = await client.request('chat',{signal,body:{action:'open_dm',arguments:{peer}}});
      if (signal.aborted || generation!==seq) return;
      await show(room.scope_id);
    } catch (e) {
      if (!signal.aborted && generation===seq) state.textContent='无法打开私聊，请重试。';
    }
  }
  async function resume() {
    const seq=++generation;
    const d = await refresh();
    if (seq!==generation || !active()) return;
    if (!d) {
      tab(true);
      return client.showChat();
    }
    const last = store('last');
    const id = d?.scopes.find(s=>s.scope_id===last)?.scope_id;
    const latest = entries.find(e=>e.time && e.kind!=='工作会话');
    return show(id || latest?.id,true);
  }
  function select(inbox,id) {
    observe=null;
    generation++;
    scope = inbox ? id : undefined;
    if (inbox) tab(false);
    el('chat-heading').replaceChildren();
    paint();
  }
  function agentsChanged() {
    if (!active()) return;
    const agents = JSON.stringify(client.listAgents().map(a=>[a.id,a.name,a.webui?.avatar?.preset]));
    const changed = lastAgents && agents!==lastAgents;
    lastAgents = agents;
    if (changed) refresh(true);
    else paint();
  }
  function sessionsChanged(sessions) {
    if (!active()) return;
    for (const s of sessions) if (!s.chat_route && s.owner===identity.owner)
      work.set(s.id,{...work.get(s.id),...s});
    paint();
  }
  function updateSession(s,preview,stamp) {
    if (!active() || s.chat_route || work.get(s.id)?.preview===preview) return;
    sessionsChanged([{...s,preview,activity:1000*(Number(stamp)||s.updated_at||s.created_at||0)}]);
  }
  function seen(id,pos) {
    if (active() && data && scope===id) {
      mark(id,pos);
      paint();
    }
  }
  function received(id,m) {
    const s = data?.scopes.find(room=>room.scope_id===id);
    if (!s || s.last_position > m.position) return;
    s.last_position=m.position;
    const text = typeof m.content==='string' ? m.content : m.content?.text || '新消息';
    s.last_message = {position:m.position,author:m.author,preview:text.slice(0,120),created_at:m.created_at};
    paint();
  }
  return {connect,saveDrafts,watch:fn=>{observe=fn;},select,newGroup,agentsChanged,sessionsChanged,updateSession,personDirectory,direct,
    enabled:active,items:()=>entries,refresh,paint,resume,seen,received,
    opened:id=>store('last',id),snapshot:()=>data,signal:()=>controller?.signal};
};
