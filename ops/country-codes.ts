// Build the local Simplified Chinese territory index from the runtime's Unicode CLDR data.
const names = new Intl.DisplayNames(["zh-Hans"],{ type:"region", fallback:"none" });
const codes: Record<string,string> = {};
for (let i=65; i<=90; i++) for(let j=65; j<=90; j++) {
  const code = String.fromCharCode(i,j);
  const name = names.of(code);
  if(name && name !== code && !["ZZ","XA","XB","UN","EU","QO","EZ"].includes(code)) codes[name]=code;
}
Object.assign(codes,{"中国":"CN","中国香港":"HK","香港":"HK","澳门":"MO","台湾":"TW","韩国":"KR","俄罗斯":"RU","英国":"GB","美国":"US","日本":"JP","德国":"DE","越南":"VN","澳大利亚":"AU","阿联酋":"AE","新加坡":"SG"});
await Bun.write(import.meta.dir+"/../accounts/src/countries.json", JSON.stringify(codes,null,2)+"\n");
