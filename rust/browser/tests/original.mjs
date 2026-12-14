// Only differential tests load dependencies from the reference checkout.
import {createRequire} from "node:module";
import {resolve} from "node:path";
import {fileURLToPath} from "node:url";

export const root=process.env.VALETUDO_ORIGINAL ?? fileURLToPath(new URL("../../../",import.meta.url));
export const src=resolve(root,"frontend/src");
export const originalRequire=createRequire(resolve(root,"frontend/package.json"));
