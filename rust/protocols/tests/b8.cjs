// Compare both legacy and modern B8 payloads with the original Node parser.
const fs = require("node:fs");
const Packet = require("../../../backend/lib/msmart/MSmartPacket");
const Parser = require("../../../backend/lib/msmart/BEightParser");
const source = fs.readFileSync(__dirname+"/../../../backend/test/lib/msmart/BEightParser_test.js","utf8");
const packets = Array.from(source.matchAll(/rawPacket = Buffer.from\("([0-9a-f]+)"/ig),m=>Packet.FROM_BYTES(Buffer.from(m[1],"hex")));
for (const [messageType,hex] of [[4,"aa01a3010203"],[4,"aa01220101020a000b000c000d00"],[3,"35120101020a000b000c000d00"],[6,"66060600000100"],[4,"aa01aa010203040506070809"],[3,"aa01ab020b"],[2,"aa0122"]]){
 packets.push(new Packet({messageType,payload:Buffer.from(hex,"hex")}));
}
console.log(JSON.stringify(packets.map(packet=>[packet.toHexString(),Parser.PARSE(packet)])));
