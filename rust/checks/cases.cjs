// Regenerate the contract from the original routers, limited to the simulator's registered features.
const fs = require('node:fs');
const base = './backend/lib/webserver';
const src = fs.readFileSync('backend/lib/robots/mock/MockValetudoRobot.js','utf8');
const caps = new Set([...src.matchAll(/new capabilities\.Mock(\w+Capability)\(/g)].map(m=>m[1]));
const cases = [];
function add(path,method='GET',obj) {
  const name = String(cases.length+1).padStart(3,'0')+'-'+method.toLowerCase()+'-'+path.slice(8).replaceAll('/','-');
  cases.push({name,method,path,...(obj ? {headers:{'Content-Type':'application/json'},body:JSON.stringify(obj)}:{})});
}
for (const dir of [base+'/doc',base+'/capabilityRouters/doc']) {
 for (const file of fs.readdirSync(dir).filter(n=>n.endsWith('.json')).sort()) {
  const spec=JSON.parse(fs.readFileSync(dir+'/'+file));
  for (const [path,methods] of Object.entries(spec)) {
   if(!methods.get || !path.startsWith('/api/v2/') || /[{}]|\/sse$|\/stream$|\/system\/|\/log\/content|\/robot\/state($|\/map$)/.test(path))continue;
   const cap = path.split('/')[5];
   if (path.includes('/capabilities/') && !caps.has(cap))continue;
   add(path);
  }
 }
}
for (const action of ['start','pause','stop','home','bad-action']) add('/api/v2/robot/capabilities/BasicControlCapability','PUT',{action});
add('/api/v2/robot/capabilities/BasicControlCapability','PUT',{});
add('/api/v2/robot/capabilities/LocateCapability','PUT',{action:'locate'});
add('/api/v2/robot/capabilities/FanSpeedControlCapability/preset','PUT',{name:'bogus'});
add('/api/v2/events/missing');
add('/api/v2/timers/missing');
fs.writeFileSync('rust/checks/requests.jsonl',cases.map(c=>JSON.stringify(c)).join('\n')+'\n');
