import {originalRequire} from "../original.mjs";
import {pathToFileURL} from "node:url";

const React=originalRequire("react");
const {renderToStaticMarkup}=originalRequire("react-dom/server");
const [Markdown,gfm,raw]=await Promise.all(
    ["react-markdown","remark-gfm","rehype-raw"].map(async name=>
        (await import(pathToFileURL(originalRequire.resolve(name)))).default)
);
export function originalMarkdown(text){
    return renderToStaticMarkup(React.createElement(Markdown,{remarkPlugins:[gfm],rehypePlugins:[raw]},text));
}
