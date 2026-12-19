import { join } from "node:path";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";

// These are the four primitives used by the project's pinned Lucide set.
export function vectors(destination: string) {
  const out = join(destination,"res","drawable");
  mkdirSync(out,{recursive:true});
  const icons = [
    "file","folder","folder-open","download","upload","refresh-cw","bold","italic","strikethrough","code","quote","at-sign","forward","message-circle-plus",
    "mic","mic-off","volume-2","volume-x","phone-off","radio","messages-square",
    "send-horizontal","chevron-right","headphones","plus","pin","user-round","smartphone",
    "shield-check","check","ellipsis","square-pen","info","globe","headset","x","palette",
    "hash","arrow-left","arrow-up","arrow-down","message-square-text","users","settings-2","layout-list",
    "panel-right-open","picture-in-picture-2","scroll-text","trash-2","megaphone","audio-lines","lock-keyhole","image","film","play","link-2",
  ];
  for(const name of icons) {
    const raw=readFileSync(join(import.meta.dir,"../assets/lucide",name+".svg"),"utf8");
    const paths:string[]=[];
    for(const [,kind,attributes] of raw.matchAll(/<(\w+)\s+([^<>]*?)\s*\/>/g)){
      const row=Object.fromEntries(Array.from(attributes.matchAll(/(\w+)="([^"]+)"/g),([,k,v])=>[k,v]));
      if(kind==="path") paths.push(row.d);
      else if(kind==="line") paths.push(`M${row.x1},${row.y1}L${row.x2},${row.y2}`);
      else if(kind==="circle"){
        const {cx:x,cy:y,r}=row;
        paths.push(`M${+x-+r},${y}a${r},${r} 0,1 0,${2*+r},0a${r},${r} 0,1 0,${-2*+r},0`);
      }else if(kind==="rect"){
        const {x,y,width:w,height:h,rx:r="0"}=row;
        const arc=`a${r},${r} 0,0 1,`;
        paths.push(`M${+x + +r},${y}h${+w-2*+r}${arc}${r},${r}v${+h-2*+r}${arc}-${r},${r}h${2*+r-+w}${arc}-${r},-${r}v${2*+r-+h}${arc}${r},-${r}Z`);
      }else throw Error("Unknown Lucide shape "+kind);
    }
    if(!paths.length||paths.some(p=>!p||p.includes("NaN")))throw Error("Bad Lucide icon "+name);
    writeFileSync(join(out,"ic_"+name.replaceAll("-","_")+".xml"),
      '<vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="24dp" android:height="24dp" android:viewportWidth="24" android:viewportHeight="24">\n'+
      paths.map(p=>'<path android:strokeColor="#FF000000" android:strokeWidth="2" android:strokeLineJoin="round" android:strokeLineCap="round" android:pathData="'+p+'"/>').join("\n")+'\n</vector>\n');
  }
}
