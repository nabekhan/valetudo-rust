// Use a fixed clock and synthetic token so each capture is deterministic.
const Codec = require("../../../backend/lib/miio/Codec");
Date.now = () => 1234567890000;
const codec = new Codec({token:Buffer.alloc(16,1)});
const messages = [
    null,
    {id:4,method:"test",params:["📷"]},
    {id:7,method:"status",params:[true, false, null, 3, -12.5]},
    {result:[{"a":1,"b":"é","c":"\n\t"}], id:2},
    "0123456789abcd"
];
console.log(JSON.stringify(messages.map(value=>[value,codec.encodeOutgoingMiioPacket(value,123).toString("hex")])));
