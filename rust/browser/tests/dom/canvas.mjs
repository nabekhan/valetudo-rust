// Happy DOM supplies events and layout inputs. Skia owns all pixel operations,
// text measurement and SVG decoding. The application bundle is unmodified.
import {createCanvas, Image, ImageData, DOMMatrix} from "@napi-rs/canvas";

export function installCanvas(window, box) {
    const proto=window.HTMLCanvasElement.prototype;
    Object.assign(globalThis, {
        Image, ImageData, DOMMatrix,
        CanvasRenderingContext2D: createCanvas(1,1).getContext("2d").constructor,
    });
    const surfaces=new WeakMap();
    for(const dimension of ["width","height"]){
        const descriptor=Object.getOwnPropertyDescriptor(proto,dimension);
        Object.defineProperty(proto,dimension,{
            ...descriptor,
            set(value){
                descriptor.set.call(this,value);
                const surface=surfaces.get(this);
                if(surface)surface[dimension]=value;
            }
        });
        Object.defineProperty(proto,dimension==="width"?"clientWidth":"clientHeight",{
            configurable:true,get(){return box[dimension]}
        });
    }
    proto.getContext=function(type){
        if(type!=="2d")return null;
        if(!surfaces.has(this)){
            const surface=createCanvas(this.width,this.height);
            surfaces.set(this,surface);
            // drawImage accepts another DOM canvas as well as image objects.
            // Pass its backing Skia canvas to the native implementation.
            const ctx=surface.getContext(type);
            const draw=ctx.drawImage.bind(ctx);
            ctx.drawImage=(src,...args)=>draw(surfaces.get(src)??src,...args);
        }
        return surfaces.get(this).getContext(type);
    };
    proto.getBoundingClientRect=function(){
        return new window.DOMRect(box.left,box.top,box.width,box.height);
    };
    Object.defineProperty(window,"devicePixelRatio",{get:()=>box.dpr});
}
