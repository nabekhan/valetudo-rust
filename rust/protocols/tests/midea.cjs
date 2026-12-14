// Run with Node in the original checkout to refresh the offline comparison.
const Parser = require("../../../backend/lib/robots/midea/MideaMapParser");
const {deflateSync} = require("node:zlib");
const encode = data => deflateSync(Buffer.from(data)).toString("base64");
const rooms = {1:{material:2,name:"Kitchen"}, 2:{material:3,name:"未命名"}};
const map = new Parser({mapHacksProvider:{getRoomMetadata:()=>rooms,isDocked:false}});
const {encodeSemanticMapInfo} = require("../../../backend/lib/robots/midea/generated/midea_protobufs");
const updates=[
 ["semantic_data", ""],
 ["map","info_map 1 10 10 12 12 "+encode([0,1,2,0,0,0,0,0,0])],
 ["evt_active_segments",{segmentIds:[2]}],
 ["map","info_map 1 10 10 12 12 "+encode([170,251,255,100,101,1,2,2,0])],
 ["map","info_map 1 10 10 12 12 "+encode([0,1,2,0,0,0,0,0,0])],
 ["dockPosition",{x:10,y:10,angle:10}],
 ["track",encode([0,10,0,10,9,96,0,10,0,11,0,100,0,10,0,12,0,100,0,12,0,12,0,10])],
 ["virtual","line 10 11 10 12 "],
 ["forbidden","forbid_zone 10 10 12 12 "],
 ["mop_forbidden","forbid_zone 11 12 10 11 "],
 ["evt_active_zones",{zones:[{pA:{x:10,y:11},pC:{x:12,y:12}}]}],
 ["semantic_data",encode(encodeSemanticMapInfo({objects:[
  {object_type:7,center_point:{x:10,y:11},ai_image_info:{confidence:80,absolute_path:"example.png"},field_4_data:[Buffer.from("a"),Buffer.from("b")]},
  {object_type:10,center_point:{x:11,y:11}},
  {object_type:4003,center_point:{x:12,y:10},timestamp_us:{low:42,high:0,unsigned:false}},
 ]}))],
 ["user_defined_carpet",encode([2,1,1,0,0,0,0,0,0,10,0,11,0,11,0,10])]
];
(async()=>{
const snapshots=[];
for (const [kind,data] of updates) {
 await map.update(kind,data);
 const snapshot=map.getCurrentMap();
 delete snapshot.metaData.nonce;
 snapshots.push(JSON.parse(JSON.stringify(snapshot)));
}
map.mapHacksProvider.isDocked=true;
const docked=map.getCurrentMap();
delete docked.metaData.nonce;
console.log(JSON.stringify({rooms,updates,snapshots,docked}));
})();
