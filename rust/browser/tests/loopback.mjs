import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {resolve} from "node:path";
import {createInterface} from "node:readline";
import {mkdtemp,rm,writeFile} from "node:fs/promises";

export async function simulator(assets,test,{embeddedMock=false}={}) {
    const tmp = await mkdtemp(resolve("target/ui-"));
    const env={VALETUDO_ASSETS:resolve(assets),PORT:"0",TMPDIR:tmp};
    if(embeddedMock){
        env.VALETUDO_CONFIG_PATH=resolve(tmp,"settings.json");
        env.VALETUDO_SERVICE_FIXTURE="{}";
        await writeFile(env.VALETUDO_CONFIG_PATH,JSON.stringify({
            embedded:true,robot:{implementation:"MockValetudoRobot"},
            oobe:{welcomeDialogDismissed:true},networkAdvertisement:{enabled:false},
            ntpClient:{enabled:false,server:"127.0.0.1",port:123,interval:28800000,timeout:10000}
        }));
    }
    const app = spawn(process.env.VALETUDO_TEST_APP ?? "../app/target/debug/valetudo", [], {
        env,
        stdio:["ignore","ignore","pipe"]
    });
    const done = once(app,"exit");
    try {
        const log = createInterface({input:app.stderr});
        const [line] = await Promise.race([once(log,"line"),done]);
        const origin = String(line).match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
        assert.ok(origin,String(line));
        return await test(origin);
    } finally {
        if (app.pid && app.exitCode===null && !app.signalCode) app.kill();
        if (app.pid) await done;
        await rm(tmp,{recursive:true,force:true});
    }
}
