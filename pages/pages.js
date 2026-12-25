// Shared by every app page. `D` holds the data inserted by the app.
const T=D.strings,$=id=>document.getElementById(id),lang=D.language;
const send=(key,value=null)=>chrome.webview.postMessage(JSON.stringify({key,value}));
const fmt=(text,...a)=>text.replace(/\{(\d)\}/g,(_,i)=>a[i]);
/* Addresses, shortcuts and names in Latin letters keep their own order between Arabic words. */
const rtl=/^(ar|he|fa|ur)\b/.test(lang);
const ordered=s=>rtl&&typeof s==='string'&&/[a-z0-9]/i.test(s)&&!/[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefc]/.test(s)?'\u2066'+s+'\u2069':s;
const el=(tag,props,...children)=>{
  const e=document.createElement(tag);
  for(const [k,v] of Object.entries(props||{})){
    if(v==null||v===false)continue;
    if(k.startsWith('on'))e[k]=v;else if(k==='class')e.className=v;else if(k==='checked'||k==='value'||k==='disabled')e[k]=v;else e.setAttribute(k,v===true?'':k==='placeholder'?ordered(v):v);
  }
  e.append(...children.flat().filter(c=>c!=null&&c!==false).map(tag==='textarea'||tag==='option'?c=>c:ordered));
  return e;
};
/* Icons that point to a side point to the other one. */
const turned={'\uE72A':'\uE72B','\uE72B':'\uE72A','\uE76B':'\uE76C','\uE76C':'\uE76B'};
const icon=glyph=>el('i',{'aria-hidden':'true'},rtl&&turned[glyph]||glyph);
const button=(label,onclick,o={})=>el('button',{type:'button',class:'b '+(o.class||''),onclick,disabled:o.disabled},o.icon&&icon(o.icon),label);
/* Text that opens or undoes something, where a button would weigh too much. */
const textLink=(label,onclick,o={})=>el('button',{type:'button',class:'link '+(o.class||''),onclick,disabled:o.disabled,title:o.title},label);
const round=(glyph,label,onclick,cls='')=>el('button',{type:'button',class:'r '+cls,title:label,'aria-label':label,onclick},icon(glyph));
const host=u=>{try{return new URL(u).host.replace(/^www\./,'')}catch{return u}};
const siteIcon=x=>{
  const letter=()=>el('span',{class:'site','aria-hidden':'true'},(x.title||host(x.url)).trim().slice(0,1)||'?');
  if(!x.icon)return letter();
  const i=el('img',{class:'site',src:'https://icons.lys/'+x.icon,alt:'',loading:'lazy'});
  i.onerror=()=>i.replaceWith(letter());
  return i;
};
const copy=text=>{
  const a=el('textarea',{value:text,style:'position:fixed;opacity:0'});
  (document.querySelector('dialog[open]')||document.body).append(a);a.select();document.execCommand('copy');a.remove();toast(T.copied);
};

/* Each petal gets its own group, so that the style can turn it. */
const lily=()=>{
  const s=document.createElementNS('http://www.w3.org/2000/svg','svg');
  s.setAttribute('viewBox','0 0 512 512');s.setAttribute('aria-hidden','true');s.setAttribute('class','lily');
  s.innerHTML=D.logo.replace(/<path[^>]*>/g,'<g>$&</g>');
  return s;
};
/* Plays the entrance of `e`. */
function enter(e){
  e.classList.remove('in');void e.offsetWidth;e.classList.add('in');
  clearTimeout(enter.timer);enter.timer=setTimeout(()=>e.classList.remove('in'),650);
}

function applyTheme(t){
  const s=document.documentElement.style;
  s.setProperty('--h',t.hue);s.setProperty('--k',t.intensity);s.colorScheme=t.dark?'dark':'light';
}
applyTheme({dark:D.dark,hue:D.space.hue,intensity:D.space.intensity});
document.documentElement.lang=lang;
/* The style only uses the start and the end of the line, so it follows. */
if(rtl)document.documentElement.dir='rtl';

/* A long title gets smaller, so that no word is cut in two. */
function fit(h){
  h.style.fontSize='';
  h.style.whiteSpace='nowrap';
  const css=getComputedStyle(h),size=parseFloat(css.fontSize),room=h.clientWidth-parseFloat(css.paddingInlineStart);
  const text=h.firstChild,word=document.createRange();
  const widths=[...text.data.matchAll(/\S+/g)].map(m=>{
    word.setStart(text,m.index);
    word.setEnd(text,m.index+m[0].length);
    return word.getBoundingClientRect().width;
  });
  const most=Math.max(...widths);
  h.style.whiteSpace='';
  if(room>0&&most>room)h.style.fontSize=Math.floor(size*room/most*10)/10+'px';
}

/* Frame */
function frame(title,placeholder){
  document.title=title;
  const search=el('input',{type:'search',id:'q',placeholder,'aria-label':placeholder,spellcheck:'false',autocomplete:'off'});
  const clear=round('\uE711',T.clear_search,()=>{search.value='';search.oninput();search.focus()});
  clear.hidden=true;
  search.addEventListener('input',()=>clear.hidden=!search.value);
  document.body.append(el('div',{id:'app'},
    el('aside',null,el('h1',null,title),el('nav',{id:'nav','aria-label':title})),
    el('main',{id:'content'},
      el('div',{class:'top'},el('label',{class:'search'},icon('\uE721'),search,clear),el('div',{class:'actions',id:'tools'})),
      el('div',{id:'intro'}),el('div',{id:'list'}))));
  const name=document.querySelector('aside h1');
  fit(name);
  addEventListener('resize',()=>fit(name));
  addEventListener('keydown',e=>{
    if(e.ctrlKey&&!e.altKey&&!e.shiftKey&&e.key.toLowerCase()==='f'){e.preventDefault();search.focus();search.select()}
    else if(e.key==='Escape'&&document.activeElement===search&&search.value)clear.click();
  });
  return search;
}
/* entries: [id, glyph, label, count, depth] */
let navShape='';
const tally=n=>n?number.format(n):'';
function nav(entries,current,choose){
  // An entry that is not open yet has a text that says so, `off`.
  // Buttons that stay are updated in place: new ones would replay their hover under the cursor.
  const shape=JSON.stringify(entries.map(([id,glyph,label,count,depth,off])=>[id,glyph,label,count!=null,depth,off]));
  if(shape===navShape)return entries.forEach(([id,,,count],i)=>{
    const b=$('nav').children[i];
    b.setAttribute('aria-current',String(id===current));b.onclick=()=>choose(id);
    if(count!=null)b.lastChild.textContent=tally(count);
  });
  navShape=shape;
  $('nav').replaceChildren(...entries.map(([id,glyph,label,count,depth,off])=>
    el('button',{type:'button',disabled:!!off,style:depth?'padding-inline-start:'+(16+depth*16)+'px':null,'aria-current':String(id===current),onclick:()=>choose(id)},icon(glyph),el('span',null,label),count!=null&&el('small',null,tally(count)),off&&el('em',null,off))));
}
const empty=(glyph,title,text,...actions)=>el('div',{class:'empty'},icon(glyph),el('b',null,title),el('p',null,text),actions.length?el('div',{class:'actions'},actions):null);

/* Menu: entries are [glyph, label, action, class] or null for a line */
let openMenu=null;
function closeMenu(focus){
  if(!openMenu)return;
  const {box,owner}=openMenu;openMenu=null;box.remove();
  if(owner){owner.setAttribute('aria-expanded','false');if(focus)owner.focus()}
}
function menu(at,entries){
  const owner=at.currentTarget instanceof HTMLButtonElement?at.currentTarget:null;
  const again=owner&&openMenu?.owner===owner;
  closeMenu();
  if(again)return;
  const box=el('div',{class:'menu',role:'menu'},entries.map(x=>x?el('button',{type:'button',role:'menuitem',class:x[3],onclick:()=>{closeMenu(true);x[2]()}},icon(x[0]),x[1]):el('hr')));
  document.body.append(box);
  openMenu={box,owner};
  const b=box.getBoundingClientRect(),r=owner?.getBoundingClientRect();
  let x=r?rtl?r.left:r.right-b.width:rtl?at.clientX-b.width:at.clientX,y=r?r.bottom+6:at.clientY;
  if(y+b.height>innerHeight-8)y=r?r.top-b.height-6:y-b.height;
  box.style.left=Math.max(8,Math.min(x,innerWidth-b.width-8))+'px';box.style.top=Math.max(8,y)+'px';
  owner?.setAttribute('aria-expanded','true');
  box.querySelector('button').focus({focusVisible:false});
  box.onkeydown=e=>{
    const v=[...box.querySelectorAll('button')],i=v.indexOf(document.activeElement);
    if(e.key==='Escape'||e.key==='Tab'){e.preventDefault();closeMenu(true)}
    else if(e.key==='ArrowDown'){e.preventDefault();v[(i+1)%v.length].focus()}
    else if(e.key==='ArrowUp'){e.preventDefault();v[(i+v.length-1)%v.length].focus()}
  };
}
addEventListener('pointerdown',e=>{if(openMenu&&!openMenu.box.contains(e.target)&&!openMenu.owner?.contains(e.target))closeMenu()});
addEventListener('scroll',()=>closeMenu());
addEventListener('blur',()=>closeMenu());

/* `accept` returns false to keep the dialog open */
function dialog(title,body,label,accept,danger){
  const d=el('dialog',{'aria-label':title},el('h2',null,title),el('form',{method:'dialog'},body,
    el('div',{class:'actions'},button(accept?T.cancel:T.close,()=>d.close(),{class:'quiet'}),accept&&el('button',{class:'b main'+(danger?' danger':'')},label))));
  d.querySelector('form').onsubmit=e=>{if(accept()===false)e.preventDefault()};
  d.onclose=()=>setTimeout(()=>d.remove(),220);
  d.onpointerdown=e=>{if(e.target===d&&(e.offsetX<0||e.offsetY<0||e.offsetX>d.offsetWidth||e.offsetY>d.offsetHeight))d.close()};
  document.body.append(d);d.showModal();
  return d;
}
let toastTimer=0;
function toast(text,undo,time){
  $('toast')?.remove();clearTimeout(toastTimer);
  const hide=()=>{const t=$('toast');t?.classList.add('out');setTimeout(()=>t?.remove(),200)};
  document.body.append(el('div',{id:'toast',role:'status'},text,undo&&textLink(T.undo,()=>{hide();undo()})));
  toastTimer=setTimeout(hide,time||(undo?7000:3500));
}

/* Numbers and dates, written the way the language does */
const number=new Intl.NumberFormat(lang);
const unit=(n,u,digits=0)=>new Intl.NumberFormat(lang,{style:'unit',unit:u,maximumFractionDigits:digits}).format(n);
const size=n=>n<1024?unit(n,'byte'):n<1048576?unit(n/1024,'kilobyte'):n<1073741824?unit(n/1048576,'megabyte',1):unit(n/1073741824,'gigabyte',2);
const span=s=>s<60?unit(Math.max(1,Math.round(s)),'second'):s<3600?unit(Math.round(s/60),'minute'):unit(s/3600,'hour',1);
const hour=new Intl.DateTimeFormat(lang,{timeStyle:'short'});
const midnight=(days=0)=>{const d=new Date;d.setHours(0,0,0,0);d.setDate(d.getDate()-days);return d.getTime()/1000};
const near=new Intl.RelativeTimeFormat(lang,{numeric:'auto'}),full=new Intl.DateTimeFormat(lang,{weekday:'long',day:'numeric',month:'long',year:'numeric'});
const dayName=t=>!t?T.older:t>=midnight()?near.format(0,'day'):t>=midnight(1)?near.format(-1,'day'):full.format(t*1000);
const fold=s=>s.normalize('NFD').replace(/\p{M}/gu,'').toLowerCase();

/* Clear browsing data, opened from the history and the settings */
function clearData(){
  const range=el('select',{id:'range'},[['3600',T.last_hour],['86400',T.last_24h],['604800',T.last_7_days],['0',T.all_time]].map(([v,t])=>el('option',{value:v},t)));
  const d=dialog(T.clear_data,[el('label',{class:'field'},T.time_range,range),
    pick('c_history',T.history,T.clear_history_hint,true),pick('c_cookies',T.cookies,T.cookies_hint,false),pick('c_cache',T.cache,T.cache_hint,true)],T.clear,()=>{
    const on=id=>d.querySelector('#'+id).checked,v={seconds:+range.value,history:on('c_history'),cookies:on('c_cookies'),cache:on('c_cache')};
    if(!v.history&&!v.cookies&&!v.cache)return false;
    send('clear_data',v);
  });
}
const exportData=()=>send('export_data');
const eraseData=()=>dialog(T.erase_data,el('p',null,T.erase_confirm),T.erase_action,()=>send('erase_data'),true);
function saveFile(name,type,text){el('a',{href:URL.createObjectURL(new Blob([text],{type})),download:name}).click()}
const receivers={theme:applyTheme,export:v=>{saveFile('lys-data.json','application/json',JSON.stringify(v,null,2));toast(T.data_exported)},cleared:()=>toast(T.cleared)};
chrome.webview.addEventListener('message',e=>{for(const [k,v] of Object.entries(e.data))receivers[k]?.(v)});

/* Controls of the settings and welcome pages */
const S=D.settings,E=D.space;
let serial=0;
const row=(title,hint,control,o={})=>{
  const id=control?.matches?.('input,select')?control.id||=('s'+serial++):null;
  const e=el('div',{class:'row '+(o.class||'')},el('div',{class:'l'},id?el('label',{for:id},title):el('b',null,title),o.note&&el('em',null,o.note),hint&&el('small',null,hint)),control);
  e.words=fold([title,hint,o.words].filter(Boolean).join(' '));
  return e;
};
const toggle=key=>el('input',{type:'checkbox',class:'switch',role:'switch',checked:S[key],onchange:e=>send(key,S[key]=e.target.checked)});
const choice=(key,options,read=v=>v)=>el('select',{onchange:e=>send(key,S[key]=read(e.target.value))},options.map(([v,t])=>{const o=el('option',{value:String(v)},t);o.selected=String(S[key])===String(v);return o}));
const cards=(key,options,change)=>el('div',{class:'cards',role:'radiogroup'},options.map(([v,t,mini])=>el('label',null,el('input',{type:'radio',name:key,checked:S[key]===v,onchange:()=>{S[key]=v;change(v)}}),mini,el('span',null,t))));
const slider=(key,max,track)=>el('input',{type:'range',min:'0',max:String(max),value:E[key],style:'--track:'+track,oninput:e=>{E[key]=+e.target.value;applyTheme({dark:D.dark,...E});send(key,E[key])}});
const mini=(kind,a,b)=>el('div',{class:'mini '+kind,style:`--a:${a};--b:${b}`},el('div',null,el('u'),el('u'),el('u')),el('s'));
const minutes=v=>v.map(n=>[n,!n?T.never:n<60?unit(n,'minute'):unit(n/60,'hour')]);
const group=(title,...rows)=>el('section',{class:'group'},title&&el('h2',null,title),rows.filter(Boolean));
/* Keys carry the name printed on the keyboard of each language. */
const keyNames={Ctrl:T.key_ctrl,Shift:T.key_shift,Home:T.key_home,PageUp:T.key_page_up,PageDown:T.key_page_down,Left:'\u2190',Right:'\u2192',Up:'\u2191',Down:'\u2193',Esc:T.key_esc};
const keys=(...k)=>el('span',{class:'keys'},k.map(x=>el('kbd',null,x)));
function shortcut([title,...names]){const k=names.map(x=>keyNames[x]||x);return row(title,null,keys(...k),{class:'key',words:k.join(' ')})}
const dark=['oklch(.22 .01 0)','oklch(.36 .015 0)'],light=['oklch(.95 .008 0)','oklch(.995 0 0)'];
const themeRow=()=>row(T.theme,T.theme_hint,cards('theme',[['dark',T.dark,mini('left',...dark)],['light',T.light,mini('left',...light)],['auto',T.auto,mini('left','linear-gradient(115deg,'+dark[0]+' 50%,'+light[0]+' 50%)','oklch(.62 .01 0)')]],v=>send('theme',v)),{class:'wide',words:[T.dark,T.light,T.auto].join(' ')});
const tabsRow=()=>row(T.tabs_position,T.tabs_position_hint,cards('tabs_top',[[false,T.tabs_left,mini('left','var(--base)','var(--softer)')],[true,T.tabs_top,mini('over','var(--base)','var(--softer)')]],v=>send('tabs_top',String(v))),{class:'wide'});
const hueRow=()=>row(T.hue,null,slider('hue',360,'linear-gradient(90deg in oklch longer hue,oklch(.75 .1 0),oklch(.75 .1 360))'));

/* Pages to read one after the other: {class, body, next, go, skip, wait}. `go` returns false to stay. */
function guide(pages,name,{changed}={}){
  let drawn=-1;
  const g={at:0,
    show(i){g.at=i;changed?.(i);g.draw();document.querySelector('.bottom .main').focus({focusVisible:false})},
    draw(){
      const at=g.at,s=pages[at];
      document.body.replaceChildren(el('main',{id:'guide','aria-label':name},
        el('section',{class:'step '+(s.class||''),'aria-label':fmt(T.step_of,at+1,pages.length)},s.body()),
        el('div',{class:'bottom'},at>0&&button(T.back,()=>g.show(at-1),{class:'quiet',disabled:s.wait}),
          el('div',{class:'dots','aria-hidden':'true'},pages.map((_,i)=>el('i',{class:i===(drawn<0?at:drawn)?'on':''}))),
          s.skip&&textLink(T.skip,s.skip),
          button(s.next||T.next,()=>{if(!s.go||s.go())g.show(at+1)},{class:'main',disabled:s.wait}))));
      if(drawn===at)return;
      // The content comes from the side it is going to, and the dot stretches from its old place.
      const step=document.querySelector('.step'),dots=document.querySelectorAll('.dots i');
      step.style.setProperty('--from',drawn<0?'0 12px':at>drawn?'28px 0':'-28px 0');
      enter(step);dots.forEach((d,i)=>d.classList.toggle('on',i===at));drawn=at;
    }};
  return g;
}

/* Import from another browser */
const importParts=()=>[['favorites',T.favorites,T.import_favorites_hint],['history',T.history,T.import_history_hint],['tabs',T.open_tabs,T.import_tabs_hint],['settings',T.settings,T.import_settings_hint]];
const pick=(id,label,hint,on=true)=>el('div',{class:'pick'},el('input',{type:'checkbox',id,checked:on}),el('label',{for:id},label),el('small',null,hint));
let importSource='';
/* Returns false when nothing is ticked. */
function startImport(source){
  const choice=Object.fromEntries(importParts().map(([id])=>[id,$('i_'+id).checked]));
  if(!Object.values(choice).some(Boolean))return false;
  importSource=source.browser;send('import',{dir:source.dir,choice});toast(T.importing,null,60000);
}
function importSummary(v){
  const names=Object.fromEntries(importParts()),found=Object.keys(names).filter(id=>v[id]).map(id=>`${names[id]} (${number.format(v[id])})`);
  const done=found.length?fmt(T.import_done,found.join(', ')):v.failed.length?'':T.import_nothing;
  return [done,v.failed.length?fmt(T.import_failed,v.failed.map(id=>names[id]).join(', '),importSource):''].filter(Boolean).join('. ');
}
const showImported=v=>toast(importSummary(v),null,8000);
const importData=()=>send('import_sources');
const importRow=()=>row(T.import_title,T.import_hint,button(T.import_action,importData));
receivers.imported=showImported;
receivers.sources=v=>{
  if(!v.length)return dialog(T.import_none,el('p',null,T.import_none_hint));
  const from=el('select',null,v.map((s,i)=>el('option',{value:String(i)},s.browser+(s.profile?' · '+s.profile:''))));
  dialog(T.import_title,[el('label',{class:'field'},T.import_browser,from),...importParts().map(([id,label,hint])=>pick('i_'+id,label,hint)),el('p',{class:'note'},T.import_passwords_note)],T.import_action,()=>startImport(v[from.value]));
};
