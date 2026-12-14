// Optional test-only installation under target/playwright.
import {webkit} from "../target/playwright/node_modules/playwright-core/index.mjs";

export async function browser(test) {
    const engine=await webkit.launch();
    const errors=[],requests=[],events=[];
    let page;
    try {
        const call=async(method,args)=>{
            switch(method){
                case "Emulation.setDeviceMetricsOverride": {
                    const {width,height,mobile,deviceScaleFactor}=args;
                    page=await engine.newPage({viewport:{width,height},isMobile:mobile,hasTouch:mobile,deviceScaleFactor,colorScheme:"light"});
                    page.on("pageerror",e=>errors.push(e.message));
                    page.on("request",r=>requests.push({method:r.method(),path:new URL(r.url()).pathname,postData:r.postData()}));
                    await page.exposeFunction("recordStateEvent",event=>events.push(event));
                    await page.addInitScript(()=>{
                        window.EventSource=class extends EventSource {
                            constructor(...args){
                                super(...args);
                                this.addEventListener("StateAttributesUpdated",e=>window.recordStateEvent(e.type));
                            }
                        };
                    });
                    return;
                }
                case "Emulation.setTouchEmulationEnabled":
                case "Emulation.setEmulatedMedia": return; // Configured at creation.
                case "Page.navigate": return page.goto(args.url);
                case "Page.captureScreenshot": return {data:await page.screenshot()};
                case "Input.dispatchTouchEvent":
                    if(args.type==="touchStart"){
                        const {x,y}=args.touchPoints[0];
                        await page.touchscreen.tap(x,y);
                    }
                    return;
                case "Input.dispatchMouseEvent":
                    if(args.type==="mousePressed")await page.mouse.click(args.x,args.y);
                    return;
                default: throw Error(method);
            }
        };
        const until=async condition=>{
            try { await page.waitForFunction("Boolean("+condition+")",null,{timeout:15000}); }
            catch(e){ throw Error(condition+" "+errors.join(", ")+" "+await page.locator("body").innerText(),{cause:e}); }
        };
        return await test({call,evaluate:code=>page.evaluate(code),until,
            click:selector=>page.locator(selector).first().click(),errors,requests,events});
    } finally {
        await engine.close();
    }
}
