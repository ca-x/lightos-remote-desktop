// Rebuild inert clipboard fragments from formatting elements only. Never mount
// remote markup, fetch its resources, or transfer active attributes to an editor.
export function formatting(input:string,plain:string) {
  if(!input || !plain || input.length>65536)return undefined;
  const safe=new Set("a b strong i em u s strike del ins sub sup mark p br div blockquote pre code ul ol li h1 h2 h3 h4 h5 h6 span table tr td th thead tbody tfoot hr".split(" "));
  const source=document.createElement("template"),output=document.createElement("template");
  source.innerHTML=input;
  const copy=(from:Node,to:Node,depth:number)=>{
    if(depth>48)return;
    for(const node of Array.from(from.childNodes)){
      if(node.nodeType===Node.TEXT_NODE){to.appendChild(node.cloneNode());continue;}
      if(node.nodeType!==Node.ELEMENT_NODE)continue;
      const original=node as HTMLElement;
      const name=original.localName;
      if(["style","script","iframe","object","svg","math","template"].includes(name))continue;
      if(!safe.has(name)){copy(node,to,depth+1);continue;}
      const current=document.createElement(name);
      const href=original.getAttribute("href");
      if(name==="a" && href && /^(https?:\/\/|mailto:)/i.test(href))current.setAttribute("href",href);
      for(const property of ["font-weight","font-style","text-decoration-line","color","background-color","text-align","white-space"]){
        const value=original.style?.getPropertyValue(property);
        if(value && /^[\w#%, .()-]+$/.test(value) && !/var\(|url\(/i.test(value))current.style.setProperty(property,value);
      }
      copy(node,current,depth+1);
      to.appendChild(current);
    }
  };
  copy(source.content,output.content,0);
  const html=output.innerHTML;
  if(!html || new TextEncoder().encode(JSON.stringify({html,text:plain})).length>88*1024)return undefined;
  return html;
}
