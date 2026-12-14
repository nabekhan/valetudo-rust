// Hit-test through the compositor. A hidden or obstructed target
// must fail even if calling its DOM click() directly would work.
export async function press({call,evaluate,until},mobile,selector){
    const target="document.querySelector("+JSON.stringify(selector)+")";
    await until(target+'?.matches(":not(:disabled)")');
    const [x,y]=await evaluate(`(()=>{
        const node=${target};
        node.scrollIntoView({block:"nearest"});
        const rect=node.getBoundingClientRect();
        return [rect.x+rect.width/2,rect.y+rect.height/2];
    })()`);
    await until(target+".contains(document.elementFromPoint("+x+","+y+"))");
    if(mobile){
        await call("Input.dispatchTouchEvent",{type:"touchStart",touchPoints:[{x,y}]});
        await call("Input.dispatchTouchEvent",{type:"touchEnd",touchPoints:[]});
    }else{
        for(const type of ["mousePressed","mouseReleased"]){
            await call("Input.dispatchMouseEvent",{type,button:"left",x,y,clickCount:1});
        }
    }
}
