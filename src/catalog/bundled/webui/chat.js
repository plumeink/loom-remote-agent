/* Group and direct messages belong to Chat. Their IDs never select an RA Session. */
window.createLoomChat = function createLoomChat(client, node, open) {
  'use strict';
  const el = id => document.getElementById(id);
  const drafts = new Map();
  const same = (a, b) => a?.issuer === b?.issuer && a?.subject === b?.subject;
  const key = actor => JSON.stringify([actor.issuer, actor.subject]);
  const textOf = m => typeof m.content === 'string' ? m.content :
    typeof m.content?.text === 'string' ? m.content.text : JSON.stringify(m.content);
  const panel = (tag, cls, ...items) => {
    const box = node(tag, cls);
    box.append(...items.filter(Boolean));
    return box;
  };
  const muted = text => node('small', 'lc-note', text);
  const errorBox = () => {
    const box = node('div', 'lc-error');
    box.setAttribute('role','alert');
    return box;
  };
  function button(label, onclick, cls = 'desk-button') {
    const b = node('button',cls,label);
    b.type = 'button';
    b.onclick = onclick;
    return b;
  }
  const show = (id, replace = false) => open('inbox', id, {root:true,replace});
  const rail = window.createChatRail(client,node,{show,drafts,dialog});
  let overlay;
  function select(active, id) {
    overlay?.abort();
    document.body.classList.toggle('in-inbox', active);
    document.body.classList.toggle('in-room', active && !!id);
    rail.select(active,id);
  }
  async function dialog(mode,peer) {
    overlay?.abort();
    overlay=new AbortController();
    const signal=AbortSignal.any([rail.signal(),overlay.signal]);
    try { await view('',false,{signal,mode,peer}); }
    catch(err) { if (!signal.aborted) el('chat-state').textContent=err.message; }
  }
  async function view(id, refreshing, {signal,mode,peer}) {
    const read = (action, args = {}) => {
      signal.throwIfAborted();
      return client.request('chat', {signal,body:{action,arguments:args}});
    };
    const data = await rail.refresh(!!mode || !!id);
    signal.throwIfAborted();
    if (!data?.enabled) throw new Error('无法读取聊天列表，请重试。');
    const {agents, me} = data;
    const {nameOf:titleFor,agentFor,label,avatar,others,title,faces}=rail.personDirectory(data);
    function member(actor, detail) {
      return panel('div','lc-profile',avatar(actor),panel('div','lc-copy',
        node('strong','',label(actor)),detail && muted(detail)));
    }
    const count = s => s.members.length + ' 人';
    function task(b, error, action) {
      return async () => {
        if (b.disabled || signal.aborted) return;
        b.disabled = true;
        error.textContent = '';
        try { await action(); }
        catch (e) { if (!signal.aborted) error.textContent = e.message; }
        finally { b.disabled = false; }
      };
    }
    function popup(text) {
      const dialog = node('dialog','lc-dialog');
      dialog.setAttribute('aria-label',text);
      const close = button('×',() => dialog.close(),'icon-button');
      close.setAttribute('aria-label','关闭');
      const error = errorBox();
      dialog.append(panel('div','dialog-heading',node('h2','',text),close),error);
      const dispose = () => dialog.close();
      signal.addEventListener('abort',dispose,{once:true});
      dialog.onclose = () => {signal.removeEventListener('abort',dispose); dialog.remove();};
      document.body.append(dialog);
      return {dialog,error};
    }

    const policies = {
      default:'默认 · 私聊、@ 或回复',
      active:'积极参与',
      silent:'仅收件',
      paused:'暂停唤醒',
      external:'交给外部接管',
    };
    function policyRow(a, scope) {
      const choice = node('select');
      choice.setAttribute('aria-label',label(a.actor) + ' 的唤醒策略');
      if (scope && ['paused','external'].includes(a.policy))
        return muted('全局策略「'+policies[a.policy]+'」生效中，请先在唤醒策略中调整。');
      if (scope) choice.add(new Option('跟随全局 · ' + (a.policy==='default'?'默认':policies[a.policy]),'inherit'));
      for (const [value,name] of Object.entries(policies)) choice.add(new Option(name,value));
      let saved = choice.value = scope ? a.scopes?.[scope] || 'inherit' : a.policy;
      const notice = node('small','lc-note');
      notice.setAttribute('role','status');
      const autonomous = node('input');
      autonomous.type = 'checkbox';
      autonomous.checked = !!a.self_manage;
      const expected = node('input');
      expected.type = 'checkbox';
      expected.checked = a.expected_replies === true;
      expected.setAttribute('aria-label', label(a.actor) + ' 的精确短答唤醒');
      choice.onchange = autonomous.onchange = expected.onchange = async () => {
        choice.disabled = autonomous.disabled = expected.disabled = true;
        notice.textContent = '正在保存…';
        try {
          await read('set_policy',{agent_id:a.agent_id,policy:choice.value,
            ...(scope ? {scope_id:scope} : {self_manage:autonomous.checked,expected_replies:expected.checked})});
          if (scope && choice.value === 'inherit') delete a.scopes?.[scope];
          else if (scope) (a.scopes ||= {})[scope] = choice.value;
          else { a.policy = choice.value; a.self_manage = autonomous.checked; a.expected_replies = expected.checked; }
          saved = choice.value;
          notice.className = 'lc-note';
          notice.textContent = '已保存';
        } catch (err) {
          choice.value = saved;
          autonomous.checked = !!a.self_manage;
          expected.checked = a.expected_replies === true;
          notice.className = 'lc-error';
          notice.textContent = err.message;
        } finally { choice.disabled = autonomous.disabled = expected.disabled = false; }
      };
      return panel('div','lc-policy',choice,!scope && panel('label','lc-auto',
        autonomous,muted('允许此 Agent 自行调整各聊天的参与方式')),
        !scope && panel('label','lc-auto',expected,
          muted('精确短答唤醒 · 仅当被提问者的回复与 Agent 发问时声明的短答完全一致，才可在群里免 @ 唤醒。')),notice);
    }
    function policiesDialog() {
      const {dialog} = popup('Agent 唤醒策略');
      dialog.append(muted('设置每个 Agent 的默认策略。单个聊天可在成员设置中另行选择。'));
      for (const a of agents) dialog.append(panel('div','lc-card',member(a.actor),policyRow(a)));
      dialog.showModal();
    }
    function membersDialog(s) {
      const group = s.kind === 'group';
      const {dialog,error} = popup(group ? '群成员与唤醒策略' : '私聊设置');
      dialog.append(muted('这里的唤醒策略只应用于当前聊天。'));
      function command(text, action, args, question, cls) {
        const b = button(text,null,cls);
        if (action === 'invite_member') args.idempotency_key = client.uid();
        b.onclick = task(b,error,async () => {
          if (question && !window.confirm(question)) return;
          await read(action,{scope_id:s.scope_id,...args});
          if (signal.aborted) return;
          if (action === 'leave_group') drafts.delete(s.scope_id);
          await show(action === 'leave_group' ? undefined : s.scope_id,true);
        });
        return b;
      }
      for (const {actor,permissions,revision} of s.members) {
        const tools = node('div','desk-controls');
        const a = agentFor(actor);
        if (group && !same(actor,me)) {
          tools.append(button('私聊',()=>{dialog.close();rail.direct(actor);},'desk-link'));
          if (s.permissions.includes('manage') && permissions?.includes('read')) {
            const muted = !permissions.includes('send');
            const rights = muted ? [...permissions,'send'] : permissions.filter(p => p!=='send');
            tools.append(command(muted?'取消禁言':'禁言','set_member_permissions',
              {actor,permissions:rights,expected_revision:revision},null,'desk-link'));
          }
          if (s.permissions.includes('remove')) tools.append(command('移除','remove_member',
            {actor},'将「'+label(actor)+'」移出群聊？','desk-link lc-danger'));
        }
        const row = panel('div','lc-line',member(actor,permissions && !permissions.includes('send') ? '已禁言' : ''),tools);
        dialog.append(panel('div','lc-card',row,a && policyRow(a,s.scope_id)));
      }
      if (group && s.permissions.includes('invite')) {
        const invitees = agents.filter(a => !s.members.some(m => same(a.actor,m.actor)));
        if (invitees.length) dialog.append(node('h3','section-label','邀请入群'));
        for (const {actor} of invitees) {
          dialog.append(panel('div','lc-line',member(actor),command('邀请','invite_member',{actor})));
        }
      }
      if (group) dialog.append(command('退出群聊','leave_group',{},'确认退出「'+title(s)+'」？','desk-link lc-danger'));
      dialog.showModal();
    }

    function startGroup() {
      const {dialog}=popup('新建群聊');
      dialog.classList.add('lc-builder');
      const form = node('form','lc-new');
      const input = node('input');
      input.placeholder = '例如 Loom 开发组';
      input.maxLength = 200;
      input.id = 'chat-group-title';
      const query = node('input');
      query.type = 'search';
      query.placeholder = '搜索 Agent';
      query.setAttribute('aria-label','搜索群成员');
      const roster = node('fieldset','lc-roster');
      const legend = node('legend','', '选择成员');
      roster.append(legend);
      const selected = new Map();
      const create = node('button','desk-button primary','创建群聊');
      create.type = 'submit';
      let busy = false, receipt;
      const preview = node('span','lc-group-preview');
      const fallback = () => Array.from(selected.values()).map(label).join('、').slice(0,200);
      function update() {
        create.disabled = busy || !selected.size;
        legend.textContent = selected.size ? '已选 '+selected.size+' 位成员' : '选择成员';
        input.placeholder = fallback() || '群名称（可选）';
        preview.replaceChildren(faces({members:[...selected.values()].map(actor=>({actor}))}));
      }
      query.oninput = () => {
        const term = query.value.trim().toLowerCase();
        for (const item of roster.querySelectorAll('label')) item.hidden = !item.textContent.toLowerCase().includes(term);
        roster.classList.toggle('lc-no-match', !roster.querySelector('label:not([hidden])'));
      };
      for (const a of agents) {
        const check = node('input');
        check.type = 'checkbox';
        check.setAttribute('aria-label',label(a.actor));
        check.onchange = () => {
          if (check.checked) selected.set(a.agent_id,a.actor);
          else selected.delete(a.agent_id);
          update();
        };
        roster.append(panel('label','lc-pick',member(a.actor),check));
        if (same(a.actor,peer)) {check.checked=true;selected.set(a.agent_id,a.actor);}
      }
      if (!agents.length) roster.append(noAgents());
      input.oninput = update;
      update();
      const error = errorBox();
      input.setAttribute('aria-label','群名称');
      form.append(panel('label','lc-field',preview,input),query,roster,
        error,panel('div','dialog-actions',muted('你会自动加入群聊'),button('取消',() => dialog.close()), create));
      form.onsubmit = async event => {
        event.preventDefault();
        if (create.disabled) return;
        busy = roster.disabled = input.disabled = true;
        error.textContent = '';
        update();
        try {
          const args = {title:input.value.trim() || fallback(),members:[...selected.values()]};
          const signature = JSON.stringify(args);
          if (receipt?.signature !== signature) receipt = {signature,key:client.uid()};
          const group = await read('create_group',{...args,idempotency_key:receipt.key});
          if (!signal.aborted) { dialog.close(); await show(group.scope_id); }
        } catch (e) {
          if (!signal.aborted) error.textContent = e.message;
        } finally {
          busy = roster.disabled = input.disabled = false;
          update();
        }
      };
      dialog.append(form);
      dialog.showModal();
      input.focus();
    }
    function noAgents() {
      return panel('div','lc-line',muted('还没有可用的 Agent。'),button('新建 Agent',() => {overlay?.abort();el('new-agent').click();}));
    }
    if (mode==='rules') return policiesDialog();
    if (mode==='group') return startGroup();
    if (!id) {
      const root = node('section','lc-directory');
      const people = node('div','lc-contacts');
      root.append(node('h2','','开始聊天'),muted('选择一位 Agent 私聊，或邀请多位成员一起讨论。'));
      for (const {actor} of agents) {
        const b = button('',()=>rail.direct(actor),'lc-item');
        b.append(avatar(actor),node('strong','',label(actor)));
        people.append(b);
      }
      if (agents.length) root.append(people,button('新建群聊',rail.newGroup,'desk-button primary'));
      else root.append(noAgents());
      return [root];
    }

    const room = data.scopes.find(s=>s.scope_id===id) || await read('get_scope',{scope_id:id});
    signal.throwIfAborted();
    const group = room.kind === 'group';
    const root = node('section','lc-room');
    const chName = title(room);
    const directPeer = !group && others(room)[0];
    const heading = button('',() => membersDialog(room),'lc-title');
    heading.append(faces(room),node('strong','',chName));
    if (group) heading.append(muted(count(room)));
    const settings = button('',() => membersDialog(room),'icon-button lc-more');
    settings.append(node('span','','•••'));
    settings.title=group?'群成员与设置':'私聊设置';
    settings.setAttribute('aria-label',settings.title);
    el('chat-heading').replaceChildren(heading,settings);
    if (!group) {
      const create = button('',()=>dialog('group',directPeer),'icon-button lc-expand');
      create.title='邀请其他 Agent 建群';
      create.setAttribute('aria-label',create.title);
      create.append(el('chat-new-group').querySelector('svg').cloneNode(true));
      settings.before(create);
    }
    rail.opened(id);
    rail.paint();
    // A room's audience can change on another tab. Rebuild controls from
    // authoritative membership, without reloading on ordinary messages.
    const roster = s => JSON.stringify([s.title,s.permissions,s.members]);
    const membership=roster(room);
    rail.watch(latest=>{
      if (signal.aborted) return;
      if (!latest) show(undefined,true);
      else if (roster(latest)!==membership) show(id,true);
    });
    const feed = node('div','lc-feed');
    feed.setAttribute('role','log');
    feed.setAttribute('aria-label',chName + ' 聊天记录');
    feed.tabIndex = 0;
    const empty = node('div','lc-welcome');
    const messages = new Map();
    const notice = errorBox();
    const form = node('form','lc-composer');
    const composeError = errorBox();
    const receipt = node('div','lc-receipt');
    receipt.setAttribute('role','status');
    const prompt = node('textarea');
    prompt.id = 'chat-message';
    prompt.setAttribute('aria-label','聊天消息');
    prompt.rows = 1;
    prompt.placeholder = group ? '发消息，@ 提及成员' : '给 '+chName+' 发消息';
    const send = node('button','lc-send','↑');
    send.setAttribute('aria-label','发送');
    send.title = 'Enter 发送 · Shift + Enter 换行';
    send.type = 'submit';
    const draft = drafts.get(id) || {body:'',mentions:[],reply:null};
    drafts.set(id,draft);
    prompt.value = draft.body;
    const chips = node('div','lc-chips');
    const picker = node('div','compose-picker');
    picker.hidden = true;
    let busy = false;
    const capable = room.permissions.includes('send');
    function sync() {
      draft.body = prompt.value;
      send.disabled = busy || !capable || !prompt.value.trim();
      prompt.style.height = 'auto';
      prompt.style.height = Math.min(152,prompt.scrollHeight) + 'px';
    }
    function tags() {
      chips.replaceChildren();
      function chip(text,remove) {
        const b = button(text+' ×',() => {
          if (!busy) {remove();tags();prompt.focus();}
        },'desk-link lc-chip');
        b.title = '取消 ' + text;
        chips.append(b);
      }
      if (draft.reply) chip('回复 '+label(draft.reply.author)+' · '+textOf(draft.reply).slice(0,50),() => draft.reply=null);
      for (const actor of draft.mentions) chip('@'+label(actor),() => {
        draft.mentions=draft.mentions.filter(a => !same(actor,a));
      });
    }
    function mention(actor) {
      if (busy || !capable) return;
      if (!draft.mentions.some(a => same(a,actor))) draft.mentions.push(actor);
      picker.hidden = true;
      tags();
      prompt.focus();
    }
    let pick = 0;
    function suggest(forced = false) {
      picker.replaceChildren();
      picker.hidden = true;
      if (!group || busy || !capable || prompt.selectionStart !== prompt.selectionEnd) return;
      const pos = prompt.selectionStart;
      const word = /(?:^|\s)@([^\s@]*)$/.exec(prompt.value.slice(0,pos));
      if (!word && !forced) return;
      const query = word?.[1].toLowerCase() || '';
      const choices = others(room).filter(a => label(a).toLowerCase().includes(query) && !draft.mentions.some(t => same(t,a)));
      for (const actor of choices) {
        const b = button('',() => {
          if (word) prompt.setRangeText('',pos-word[1].length-1,pos,'end');
          mention(actor);
          sync();
        },'quick-item');
        b.append(member(actor));
        b.onpointerdown = e => e.preventDefault();
        picker.append(b);
      }
      if (!choices.length) return;
      pick = 0;
      picker.children[0].setAttribute('aria-selected','true');
      picker.hidden = false;
    }
    const at = button('@',() => {
      prompt.focus();
      if (picker.hidden) suggest(true);
      else picker.hidden = true;
    },'lc-access');
    at.title='@ 提及';
    at.setAttribute('aria-label',at.title);
    at.onpointerdown = e => e.preventDefault();
    prompt.oninput = event => {sync(); if (!event.isComposing) suggest();};
    prompt.oncompositionend = () => suggest();
    prompt.onblur = () => {picker.hidden = true;};
    prompt.onclick = () => suggest();
    prompt.onkeydown = event => {
      if (event.isComposing) return;
      if (!picker.hidden) {
        if (event.key === 'Escape') {picker.hidden = true; return;}
        if (['ArrowUp','ArrowDown'].includes(event.key)) {
          event.preventDefault();
          const list = picker.children;
          list[pick].removeAttribute('aria-selected');
          pick = (pick + list.length + (event.key==='ArrowUp'?-1:1))%list.length;
          list[pick].setAttribute('aria-selected','true');
          list[pick].scrollIntoView({block:'nearest'});
          return;
        }
        if (event.key === 'Enter' || event.key === 'Tab') {
          event.preventDefault();
          picker.children[pick].click();
          return;
        }
      }
      if (event.key === 'Enter' && !event.shiftKey) {
        event.preventDefault();
        form.requestSubmit();
      }
    };
    function allMentions() {
      const selected = new Map(draft.mentions.map(a => [key(a),a]));
      // Pasted mentions must identify one member. Two equal display names
      // require the picker, which carries the complete actor reference.
      const members = others(room);
      const names = members.map(a => agentFor(a) ? titleFor(agentFor(a)) : a.subject);
      for (const token of prompt.value.matchAll(/(?:^|\s)@([^\s@，。！？、：；,;!?]+)/gu)) {
        const indexes = names.map((s,i) => s===token[1]?i:-1).filter(i => i>=0);
        if (indexes.length > 1) throw new Error('有同名成员，请用「@ 提及」选择具体成员。');
        if (indexes.length) {
          const actor = members[indexes[0]];
          selected.set(key(actor),actor);
        }
      }
      return [...selected.values()];
    }

    const colors = ['#087969','#9b4786','#435bac','#9f5431','#7062b9','#26738c'];
    const palette = new Map(agents.map((a,i)=>[key(a.actor),colors[i%colors.length]]));
    const lines = new Map();
    const older = node('button','lc-history','查看更早的消息');
    older.type='button';
    let before=Math.max(0,Number(room.last_position || 0)-50);
    if (before>0) feed.append(older);
    function bubble(m) {
      const mine = same(m.author,me);
      const box = node('div','lc-bubble');
      const quote = messages.get(m.reply_to_message_id);
      if (quote) {
        const jump = button(label(quote.author)+' · '+textOf(quote).slice(0,130),()=>{
          const line = lines.get(quote.message_id);
          line?.scrollIntoView({block:'center'});
          line?.focus({preventScroll:true});
        },'lc-quote');
        box.append(jump);
      }
      else if (m.reply_to_message_id) box.append(node('div','lc-quote','回复了一条较早的消息'));
      const mentions = new Map((m.mentions||[]).map(a=>['@'+label(a),a]));
      const text = textOf(m);
      for (const token of mentions.keys()) {
        if (!text.includes(token)) box.append(node('span','lc-mentions',token+' '));
      }
      let start=0;
      for (const match of text.matchAll(/@[^\s@，。！？、：；,;!?]+/gu)) {
        if (!mentions.has(match[0])) continue;
        box.append(text.slice(start,match.index),node('span','lc-mentions',match[0]));
        start=match.index+match[0].length;
      }
      box.append(text.slice(start));
      const stamp = new Date(m.created_at);
      const time = node('time','',stamp.toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false}));
      time.title = stamp.toLocaleString('zh-CN');
      const tools = panel('div','lc-byline',node('strong','',label(m.author)),time);
      if (capable) {
        tools.append(button('回复',() => {
          if (!busy) {draft.reply=m;tags();prompt.focus();}
        },'desk-link'));
        if (!mine && group) tools.append(button('@',() => mention(m.author),'desk-link'));
      }
      let face;
      if (!mine && group && agentFor(m.author)) {
        face=button('',()=>rail.direct(m.author),'lc-to-dm');
        face.title='私聊 '+label(m.author);
        face.setAttribute('aria-label',face.title);
        face.append(avatar(m.author));
      } else if (!mine) face=avatar(m.author);
      const line = panel('article','lc-line-msg'+(mine?' lc-self':''),face,panel('div','lc-txt',tools,box));
      line.style.setProperty('--lc-author',palette.get(key(m.author))||'var(--secondary)');
      line.tabIndex=-1;
      lines.set(m.message_id,line);
      return line;
    }
    function welcome() {
      empty.replaceChildren(faces(room),node('strong','',chName),
        muted(group?'选一位成员开启讨论。默认情况下，Agent 被提及或收到回复时才会参与。':'发一条消息，开始与 '+chName+' 的对话。'));
      if (group && capable) {
        const bar = node('div','desk-controls');
        for (const actor of others(room)) {
          const b = button('@'+label(actor),() => mention(actor));
          b.prepend(avatar(actor));
          bar.append(b);
        }
        empty.append(bar);
      }
      feed.append(empty);
    }
    if (capable) {
      tags();sync();
      let access = group && at;
      const peers = agents.filter(a=>!same(a.actor,directPeer));
      if (!group && peers.length && agentFor(directPeer)) {
        access = button('',()=>{
          if (busy) return;
          const {dialog}=popup('请'+chName+'联系其他 Agent');
          dialog.append(muted('选好联系人后，补充要说的内容再发送。对方的私聊只有双方可见。'));
          for (const {actor} of peers) {
            const b=button('',()=>{
              const prefix='请你私聊「'+label(actor)+'」，';
              if (!prompt.value.startsWith(prefix)) prompt.value=prefix+prompt.value;
              dialog.close();
              sync();
              prompt.focus();
              prompt.setSelectionRange(prompt.value.length,prompt.value.length);
            },'lc-item');
            b.append(avatar(actor),node('strong','',label(actor)));
            dialog.append(b);
          }
          dialog.showModal();
        },'lc-access');
        access.classList.add('lc-delegate');
        access.append(node('span','','请 TA 联络'));
        access.title='请 TA 联系其他 Agent';
        access.setAttribute('aria-label',access.title);
      }
      form.append(picker,chips,panel('div','lc-tools',access,prompt,send));
    } else form.append(muted('你在此聊天中没有发送权限。'));
    const jump = button('↓  最新消息',()=>{feed.scrollTop=feed.scrollHeight;track();},'lc-latest');
    jump.hidden=true;
    root.append(feed,notice,composeError,receipt,form);
    form.prepend(jump);

    let after = before, pending = false, timer, again = false, lastStamp=0, loaded=false, seen=0;
    const nearEnd=()=>feed.scrollHeight-feed.clientHeight-feed.scrollTop<60;
    function track() {
      if (signal.aborted || document.hidden) return;
      jump.hidden=nearEnd();
      if (jump.hidden && seen < after) rail.seen(id,seen=after);
    }
    feed.onscroll=track;
    const stampOf=stamp=>node('time','lc-stamp',new Date(stamp).toLocaleString('zh-CN',
      {month:'long',day:'numeric',hour:'2-digit',minute:'2-digit',hour12:false}));
    older.onclick=task(older,notice,async()=>{
      const start=Math.max(0,before-50);
      const page=await read('read_history',{scope_id:id,after:start,limit:before-start});
      if (signal.aborted) return;
      const anchor=feed.querySelector('article');
      const top=anchor?.getBoundingClientRect().top;
      const fragment=document.createDocumentFragment();
      let prev=0;
      for (const msg of page.messages) {
        if (msg.scope_id!==id || msg.position>before || messages.has(msg.message_id)) continue;
        const stamp=Date.parse(msg.created_at);
        if (stamp-prev>300000) fragment.append(stampOf(stamp));
        prev=stamp;
        messages.set(msg.message_id,msg);
        fragment.append(bubble(msg));
      }
      older.after(fragment);
      before=start;
      if (!before) older.remove();
      if (anchor) feed.scrollTop+=anchor.getBoundingClientRect().top-top;
    });
    async function refresh() {
      if (signal.aborted || document.hidden) return;
      if (pending) {again=true;return;}
      pending = true;
      clearTimeout(timer);
      try {
        const page = await read('read_history',{scope_id:id,after,limit:100});
        if (signal.aborted) return;
        const follow = !loaded || nearEnd();
        notice.textContent = '';
        if (page.messages.length) {
          empty.remove();
          for (const msg of page.messages) {
            if (msg.position<=after || msg.scope_id!==id) continue;
            const stamp=Date.parse(msg.created_at);
            if (stamp-lastStamp > 300000) feed.append(stampOf(stamp));
            lastStamp=stamp;
            const line=bubble(msg);
            if (loaded && follow) line.classList.add('lc-arrived');
            feed.append(line);
            messages.set(msg.message_id,msg);
            after = msg.position;
          }
          const latest=page.messages.at(-1);
          if (latest.scope_id===id) rail.received(id,latest);
          if (follow) feed.scrollTop = feed.scrollHeight;
          if (page.has_more) again=true;
        } else if (!messages.size && !empty.isConnected) welcome();
        loaded=!page.has_more;
        track();
      } catch (err) {
        if (!signal.aborted) {
          // A denied Chat RPC and a disconnected gateway may both surface
          // as 502. Only a fresh, authoritative membership view can tell.
          let denied = [403,404].includes(err.status);
          if (!denied && err.status === 502) {
            try {
              const current = await client.request('chat',{signal});
              denied = !current.enabled || !current.scopes.some(s=>s.scope_id===id);
            } catch { /* transient transport failure, retry below */ }
          }
          if (signal.aborted) return;
          if (denied) {
            if (el('chat-heading').contains(heading)) el('chat-heading').replaceChildren();
            feed.replaceChildren();form.remove();messages.clear();lines.clear();drafts.delete(id);rail.refresh(true);
            notice.textContent = '已失去聊天访问权限。';
            return;
          }
          notice.textContent = '同步暂时中断，稍后自动重试。'+err.message;
        }
      } finally {
        pending = false;
        if (!signal.aborted && form.parentElement) timer = setTimeout(refresh,again?40:2200);
        again = false;
      }
    }
    let receiptTimer;
    signal.addEventListener('abort',()=>{
      clearTimeout(timer);
      clearTimeout(receiptTimer);
    },{once:true});
    document.addEventListener('visibilitychange',refresh,{signal});
    form.onsubmit = async e => {
      e.preventDefault();
      if (send.disabled || busy || !capable) return;
      busy = prompt.disabled = at.disabled = true;
      composeError.textContent = '';
      clearTimeout(receiptTimer);
      receipt.textContent='发送中…';
      picker.hidden = true;
      sync();
      try {
        const args = {scope_id:id,content:prompt.value.trim()};
        if (draft.reply) args.reply_to = draft.reply.message_id;
        const mentions = group ? allMentions() : [];
        if (mentions.length) args.mentions = mentions;
        const signature = JSON.stringify(args);
        if (draft.receipt?.signature !== signature) draft.receipt = {signature,key:client.uid()};
        await read('send_message',{...args,idempotency_key:draft.receipt.key});
        if (signal.aborted) return;
        // Only the human's own send has been acknowledged. Never infer delivery
        // or completion inside a different, private Agent conversation.
        if (group) {
          receipt.textContent = mentions.length || draft.reply
            ? '已发到群聊' : '已发到群聊 · @ 成员可邀请回复';
        } else {
          receipt.replaceChildren(node('span','','已发送给'),avatar(directPeer),node('strong','',chName));
        }
        receiptTimer=setTimeout(()=>receipt.replaceChildren(),3200);
        draft.body = prompt.value = '';
        draft.reply = draft.receipt = null;
        draft.mentions = [];
        rail.paint();
        tags();
        feed.scrollTop = feed.scrollHeight;
        refresh();
      } catch (err) {
        if (!signal.aborted) {
          receipt.replaceChildren();
          composeError.textContent = err.message;
        }
      } finally {
        busy = prompt.disabled = at.disabled = false;
        sync();
        if (!signal.aborted) prompt.focus();
      }
    };
    requestAnimationFrame(() => {
      if (!signal.aborted) {sync();refresh();}
    });
    return [root];
  }
  return {...rail,select,view};
};
