/* This engine cannot decode H.264. Where a video needs it, a note takes its place, instead of a black box or an error
   that blames the browser. Sites ask about H.264 even when they send something else, so a question proves nothing: the
   video must also be wanted, and get nothing. */
(o=>{
  const proto=self.HTMLMediaElement?.prototype;
  if(!proto||!self.HTMLVideoElement)return;
  const H264=/\bavc[13]\b|\bh\.?264\b/i,FILE=/\.(mp4|m4v|mov|m3u8)([?#]|$)/i;
  // The player of Twitch looks at the formats out of our sight, and gives up before it touches the video.
  const eager=/(^|\.)twitch\.tv$/.test(location.hostname);
  let refused=false,failed=false,fed=false;
  const wanted=new WeakSet,closed=new WeakSet,notes=new Map;

  // What the players of sites ask for, and what they get.
  const wrap=(object,name,apply)=>{if(object?.[name])object[name]=new Proxy(object[name],{apply})};
  const asks=(f,self,args)=>{const r=Reflect.apply(f,self,args);if(!r&&H264.test(args[0])){refused=true;soon(6000)}return r};
  const feeds=(f,self,args)=>{
    try{const r=Reflect.apply(f,self,args);if(/^video/i.test(args[0]))fed=true;return r}
    catch(e){if(H264.test(args[0])){failed=true;soon(1500)}throw e}
  };
  for(const source of [self.MediaSource,self.ManagedMediaSource]){
    wrap(source,'isTypeSupported',asks);
    wrap(source?.prototype,'addSourceBuffer',feeds);
  }
  wrap(self.SourceBuffer?.prototype,'changeType',feeds);
  wrap(proto,'canPlayType',asks);
  wrap(proto,'play',(f,self,args)=>{if(self instanceof HTMLVideoElement){wanted.add(self);if(refused)soon(6000)}return Reflect.apply(f,self,args)});

  // The reason is only given for the files of the site itself. For the others, the name of the file has to do.
  const isBadFile=v=>{
    if(v.error?.message)return /no supported streams/i.test(v.error.message);
    if(v.networkState!==HTMLMediaElement.NETWORK_NO_SOURCE)return false;
    const sources=[...v.querySelectorAll('source')];
    if(!v.hasAttribute('src')&&sources.some(s=>H264.test(s.type)))return true;
    const urls=v.hasAttribute('src')?[v.src]:sources.map(s=>s.src);
    return urls.some(u=>FILE.test(u));
  };
  const isBlocked=v=>{
    if(v.readyState||v.srcObject instanceof MediaStream||closed.has(v))return false;
    if(isBadFile(v)||eager)return true;
    const asked=wanted.has(v)||v.autoplay;
    return !fed&&(failed&&(asked||v.src.startsWith('blob:')||!!v.srcObject)||refused&&asked);
  };

  const el=(tag,props,...children)=>{const e=Object.assign(document.createElement(tag),props);e.append(...children);return e};
  const svg=(tag,props,...children)=>{
    const e=document.createElementNS('http://www.w3.org/2000/svg',tag);
    for(const [k,v] of Object.entries(props))e.setAttribute(k,v);
    e.append(...children);
    return e;
  };
  const petals=()=>[...o.logo.matchAll(/<path([^>]*)>/g)].map(([,a])=>svg('path',Object.fromEntries([...a.matchAll(/([\w-]+)="([^"]*)"/g)].map(m=>[m[1],m[2]]))));
  const drop=v=>{const n=notes.get(v);if(n){n.watch.disconnect();n.host.remove();notes.delete(v)}};
  // Alone in its tab, the video leaves the whole page to the note.
  const alone=/^video\//.test(document.contentType);
  const cover=v=>{
    if(notes.has(v)||!v.isConnected)return;
    const box=v.getBoundingClientRect();
    if(!alone&&(box.width<160||box.height<90))return;
    const host=el('lys-video'),root=host.attachShadow({mode:'closed'}),sheet=new CSSStyleSheet;
    sheet.replaceSync(`
:host{all:initial;position:${alone?'fixed':'absolute'};z-index:2147483647;container-type:size;overflow:hidden;border-radius:inherit}
main{box-sizing:border-box;width:100%;height:100%;padding:12px 20px;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:10px;text-align:center;background:#1f1a1b;color:#f4eeef;font:14px/1.45 Inter,system-ui,sans-serif;user-select:none;cursor:default}
svg.logo{width:48px;height:48px;fill:#fb7ba2;flex:none}
h1{margin:0;font-size:19px;line-height:1.25;font-weight:600;text-wrap:balance}
p{margin:0;max-width:46ch;color:#bdb1b4;text-wrap:pretty}
button{position:absolute;inset-block-start:8px;inset-inline-end:8px;width:32px;height:32px;padding:8px;border:0;border-radius:8px;background:none;cursor:pointer}
button svg{display:block;width:16px;height:16px;stroke:#bdb1b4;stroke-width:1.5;stroke-linecap:round}
button:hover{background:#ffffff1a}
:focus-visible{outline:2px solid #f4eeef;outline-offset:-2px}
@container (max-height:230px) or (max-width:300px){svg.logo{display:none}h1{font-size:15px}p{font-size:12px}}
@container (max-height:150px) or (max-width:220px){p{display:none}h1{font-size:13px}main{padding:8px 36px}}`);
    root.adoptedStyleSheets=[sheet];
    const close=el('button',{type:'button',title:o.close,ariaLabel:o.close,onclick:e=>{e.stopPropagation();closed.add(v);drop(v)}},
      svg('svg',{viewBox:'0 0 16 16','aria-hidden':'true'},svg('path',{d:'M3 3l10 10M13 3L3 13'})));
    root.append(el('main',{lang:o.language,dir:o.rtl?'rtl':'ltr'},svg('svg',{class:'logo',viewBox:'0 0 512 512','aria-hidden':'true'},...petals()),el('h1',{},o.title),el('p',{},o.text),close));
    // The clicks on the note are not for the player under it.
    for(const name of ['click','dblclick','pointerdown','mousedown'])host.addEventListener(name,e=>e.stopPropagation());
    const place=()=>{
      if(!v.isConnected)return drop(v);
      if(alone)host.style.inset='0';
      else Object.assign(host.style,{left:v.offsetLeft+'px',top:v.offsetTop+'px',width:v.offsetWidth+'px',height:v.offsetHeight+'px'});
    };
    const watch=new ResizeObserver(place);
    watch.observe(v);
    notes.set(v,{host,watch});
    (alone?document.documentElement:v.parentNode).append(host);
    place();
  };

  const look=()=>document.querySelectorAll('video').forEach(v=>isBlocked(v)?cover(v):drop(v));
  const due=new Map;
  function soon(wait){if(!due.has(wait))due.set(wait,setTimeout(()=>{due.delete(wait);look()},wait))}
  if(eager)setInterval(look,4000);
  // The errors of `source` elements and of videos do not bubble.
  addEventListener('error',e=>{if(e.target instanceof HTMLVideoElement||e.target instanceof HTMLSourceElement)soon(300)},true);
  for(const name of ['loadedmetadata','playing','emptied'])addEventListener(name,e=>{if(e.target instanceof HTMLVideoElement){drop(e.target);if(name==='emptied')soon(6000)}},true);
  addEventListener('click',e=>{
    if(!e.isTrusted||!refused)return;
    for(const v of document.querySelectorAll('video')){
      const r=v.getBoundingClientRect();
      if(e.clientX>r.left&&e.clientX<r.right&&e.clientY>r.top&&e.clientY<r.bottom){wanted.add(v);soon(6000)}
    }
  },true);
})
