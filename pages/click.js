/* Tells Lys which link the user presses, so that a pop-up opened by a script is not taken for it. Lys adds it before
   the scripts of the site. */
(()=>{
  const host=window.chrome?.webview;
  if(!host)return;
  const post=host.postMessage.bind(host),path=Event.prototype.composedPath,call=Reflect.apply;
  const read=(e,name)=>call(Element.prototype.getAttribute,e,[name]);
  const full=url=>{try{return new URL(url,document.baseURI).href}catch{return ''}};
  // The address of a link, or the one that a button sends its form to.
  const target=(e,enter)=>{
    for(const x of call(path,e,[])){
      if(x.nodeType!==1)continue;
      const kind=x.localName,link=read(x,'href')??read(x,'xlink:href');
      if((kind==='a'||kind==='area')&&link!==null)return full(link);
      const sends=kind==='button'&&x.type==='submit'||kind==='input'&&(enter||/^(submit|image)$/.test(x.type));
      if(sends&&x.form)return full(read(x,'formaction')??read(x.form,'action')??'');
    }
    return '';
  };
  const tell=e=>{if(e.isTrusted)post('nav-link'+target(e,e.type==='keydown').slice(0,8000))};
  // Some sites change the address of a link while it is pressed.
  for(const type of ['pointerdown','contextmenu','click','auxclick'])addEventListener(type,tell,true);
  for(const type of ['click','auxclick'])addEventListener(type,tell);
  addEventListener('keydown',e=>{if(e.key==='Enter'||e.key===' ')tell(e)},true);
})();
