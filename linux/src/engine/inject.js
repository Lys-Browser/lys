/* Runs after `pages/inject.js`. It tells what WebView2 says by itself, and CEF does not. */
(()=>{
  const host=window.chrome?.webview;
  if(!host||self!==top)return;
  const tell=m=>host.postMessage(m);

  // Whether something can be heard. Some players keep their sound out of the page.
  const all=new Set,proto=self.HTMLMediaElement?.prototype;
  let sound=false,timer=0;
  const heard=e=>!e.paused&&!e.ended&&!e.muted&&e.volume>0&&e.readyState>2&&(e.webkitAudioDecodedByteCount>0||!!e.srcObject?.getAudioTracks?.().length);
  const look=()=>{
    let playing=false,now=false;
    for(const r of all){const e=r.deref();if(!e||e.paused)all.delete(r);else{playing=true;now||=heard(e)}}
    if(now!==sound)tell('nav-sound'+(+(sound=now)));
    if(!playing){clearInterval(timer);timer=0}else timer||=setInterval(look,1000);
  };
  const note=e=>{if(e instanceof HTMLMediaElement){if(![...all].some(r=>r.deref()===e))all.add(new WeakRef(e));look()}};
  if(proto){
    for(const name of ['playing','volumechange'])addEventListener(name,e=>note(e.target),true);
    for(const name of ['pause','ended','emptied'])addEventListener(name,look,true);
    const play=proto.play;
    proto.play=function(){if(!this.isConnected)this.addEventListener('playing',()=>note(this),{once:true});return play.apply(this,arguments)};
    addEventListener('pagehide',()=>{if(sound)tell('nav-sound0');sound=false});
  }

  // A tab that shows notifications must not sleep.
  if(self.Notification)self.Notification=new Proxy(Notification,{construct(t,a,n){tell('nav-notify');return Reflect.construct(t,a,n)}});

  // The size of the page changes with the wheel and the keys. A new one always gives the page another width.
  let ratio=devicePixelRatio;
  addEventListener('resize',()=>{if(devicePixelRatio!==ratio){ratio=devicePixelRatio;tell('nav-zoom')}});
})();
