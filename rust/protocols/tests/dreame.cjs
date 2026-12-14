// Two repository samples do not have v2 expectations in DreameMapParser_test.js.
const {readFileSync}=require("node:fs");
const Parser=require("../../../backend/lib/robots/dreame/DreameMapParser");
const sample=name=>readFileSync(__dirname+"/../../../backend/test/lib/robots/dreame/res/map/"+name+".bin");
(async()=>{
    const maps=[await Parser.PARSE(sample("1c_map_01"))];
    for(const {map} of JSON.parse(sample("d9_1093_multi_map")).mapstr){
        maps.push(await Parser.PARSE(await Parser.PREPROCESS(map)));
    }
    for(const map of maps) delete map.metaData.nonce;
    console.log(JSON.stringify(maps));
})();
