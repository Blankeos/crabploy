import { For, onMount } from "solid-js"
import { withBasePath } from "@/utils/base-path"
import templates from "./_data/templates"

export const sidebar = false
export const toc = false
export const title = "Crabploy"
export const description = "Zero-downtime deploys, rollbacks and previews from your terminal."

/* Icons: Lucide (ISC) for the interface, real brand marks for "Works with".
   Sources and licences are listed in docs-site/DESIGN.md. Only the icons used are inlined. */
const LUCIDE: Record<string, string> = {
 "zap": "<path fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\" d=\"M15.914 4a1.5 1.5 0 0 0-2.474-1.561l-9 9A1.5 1.5 0 0 0 5.5 14h4.002a.5.5 0 0 1 .471.666L8.086 20a1.5 1.5 0 0 0 2.475 1.56l9-9A1.5 1.5 0 0 0 18.5 10h-3.997a.5.5 0 0 1-.472-.667z\"/>",
 "undo-2": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M9 14L4 9l5-5\"/><path d=\"M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11\"/></g>",
 "git-pull-request": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><circle cx=\"18\" cy=\"18\" r=\"3\"/><circle cx=\"6\" cy=\"6\" r=\"3\"/><path d=\"M13 6h3a2 2 0 0 1 2 2v7M6 9v12\"/></g>",
 "key-round": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z\"/><circle cx=\"16.5\" cy=\"7.5\" r=\".5\" fill=\"currentColor\"/></g>",
 "database-backup": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><ellipse cx=\"12\" cy=\"5\" rx=\"9\" ry=\"3\"/><path d=\"M3 12a9 3 0 0 0 5 2.69M21 9.3V5\"/><path d=\"M3 5v14a9 3 0 0 0 6.47 2.88M12 12v4h4\"/><path d=\"M13 20a5 5 0 0 0 9-3a4.5 4.5 0 0 0-4.5-4.5c-1.33 0-2.54.54-3.41 1.41L12 16\"/></g>",
 "package": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73zm1 .27V12\"/><path d=\"M3.29 7L12 12l8.71-5M7.5 4.27l9 5.15\"/></g>",
 "terminal": "<path fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\" d=\"M12 19h8M4 17l6-6l-6-6\"/>",
 "server": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><rect width=\"20\" height=\"8\" x=\"2\" y=\"2\" rx=\"2\" ry=\"2\"/><rect width=\"20\" height=\"8\" x=\"2\" y=\"14\" rx=\"2\" ry=\"2\"/><path d=\"M6 6h.01M6 18h.01\"/></g>",
 "laptop": "<path fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\" d=\"M18 5a2 2 0 0 1 2 2v8.526a2 2 0 0 0 .212.897l1.068 2.127a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45l1.068-2.127A2 2 0 0 0 4 15.526V7a2 2 0 0 1 2-2zm2.054 10.987H3.946\"/>",
 "circle-check": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"m16 9l-5.5 5.5L8 12\"/></g>",
 "arrow-right": "<path fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\" d=\"M5 12h14m-7-7l7 7l-7 7\"/>",
 "shield-check": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z\"/><path d=\"m9 12l2 2l4-4\"/></g>",
 "file-text": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z\"/><path d=\"M14 2v5a1 1 0 0 0 1 1h5M10 9H8m8 4H8m8 4H8\"/></g>",
 "rocket": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09\"/><path d=\"M9 12a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.4 22.4 0 0 1-4 2z\"/><path d=\"M9 12H4s.55-3.03 2-4c1.62-1.08 5 .05 5 .05\"/></g>",
 "boxes": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M2.97 12.92A2 2 0 0 0 2 14.63v3.24a2 2 0 0 0 .97 1.71l3 1.8a2 2 0 0 0 2.06 0L12 19v-5.5l-5-3zM7 16.5l-4.74-2.85M7 16.5l5-3m-5 3v5.17m5-8.17V19l3.97 2.38a2 2 0 0 0 2.06 0l3-1.8a2 2 0 0 0 .97-1.71v-3.24a2 2 0 0 0-.97-1.71L17 10.5zm5 3l-5-3m5 3l4.74-2.85M17 16.5v5.17\"/><path d=\"M7.97 4.42A2 2 0 0 0 7 6.13v4.37l5 3l5-3V6.13a2 2 0 0 0-.97-1.71l-3-1.8a2 2 0 0 0-2.06 0zM12 8L7.26 5.15M12 8l4.74-2.85M12 13.5V8\"/></g>",
 "copy": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><rect width=\"14\" height=\"14\" x=\"8\" y=\"8\" rx=\"2\" ry=\"2\"/><path d=\"M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2\"/></g>",
 "timer": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M10 2h4m-2 12l3-3\"/><circle cx=\"12\" cy=\"14\" r=\"8\"/></g>"
}
const BRANDS: Record<string, string> = {
 "docker": "<path fill=\"currentColor\" d=\"M20.5 5A2.5 2.5 0 0 0 18 7.5A2.5 2.5 0 0 0 15.5 5H12v2a3 3 0 0 0 3 3h1.5v1.5H15A4.5 4.5 0 0 1 10.5 7V5H4a4 4 0 0 0-4 4v6a4 4 0 0 0 4 4h11a4 4 0 0 0 4-4v-5h2a3 3 0 0 0 3-3V5Z\"/>",
 "postgresql": "<path fill=\"currentColor\" d=\"M23.56 14.723a.5.5 0 0 0-.057-.12q-.21-.395-1.007-.231c-1.654.34-2.294.13-2.526-.02c1.342-2.048 2.445-4.522 3.041-6.83c.272-1.05.798-3.523.122-4.73a1.6 1.6 0 0 0-.15-.236C21.693.91 19.8.025 17.51.001c-1.495-.016-2.77.346-3.116.479a10 10 0 0 0-.516-.082a8 8 0 0 0-1.312-.127c-1.182-.019-2.203.264-3.05.84C8.66.79 4.729-.534 2.296 1.19C.935 2.153.309 3.873.43 6.304c.041.818.507 3.334 1.243 5.744q.69 2.26 1.433 3.582q.83 1.493 1.714 1.79c.448.148 1.133.143 1.858-.729a56 56 0 0 1 1.945-2.206c.435.235.906.362 1.39.377v.004a11 11 0 0 0-.247.305c-.339.43-.41.52-1.5.745c-.31.064-1.134.233-1.146.811a.6.6 0 0 0 .091.327c.227.423.922.61 1.015.633c1.335.333 2.505.092 3.372-.679c-.017 2.231.077 4.418.345 5.088c.221.553.762 1.904 2.47 1.904q.375.001.829-.094c1.782-.382 2.556-1.17 2.855-2.906c.15-.87.402-2.875.539-4.101c.017-.07.036-.12.057-.136c0 0 .07-.048.427.03l.044.007l.254.022l.015.001c.847.039 1.911-.142 2.531-.43c.644-.3 1.806-1.033 1.595-1.67M2.37 11.876c-.744-2.435-1.178-4.885-1.212-5.571c-.109-2.172.417-3.683 1.562-4.493c1.837-1.299 4.84-.54 6.108-.13l-.01.01C6.795 3.734 6.843 7.226 6.85 7.44c0 .082.006.199.016.36c.034.586.1 1.68-.074 2.918c-.16 1.15.194 2.276.973 3.089q.12.126.252.237c-.347.371-1.1 1.193-1.903 2.158c-.568.682-.96.551-1.088.508c-.392-.13-.813-.587-1.239-1.322c-.48-.839-.963-2.032-1.415-3.512m6.007 5.088a1.6 1.6 0 0 1-.432-.178c.089-.039.237-.09.483-.14c1.284-.265 1.482-.451 1.915-1a8 8 0 0 1 .367-.443a.4.4 0 0 0 .074-.13c.17-.151.272-.11.436-.042c.156.065.308.26.37.475c.03.102.062.295-.045.445c-.904 1.266-2.222 1.25-3.168 1.013m2.094-3.988l-.052.14c-.133.357-.257.689-.334 1.004c-.667-.002-1.317-.288-1.81-.803c-.628-.655-.913-1.566-.783-2.5c.183-1.308.116-2.447.08-3.059l-.013-.22c.296-.262 1.666-.996 2.643-.772c.446.102.718.406.83.928c.585 2.704.078 3.83-.33 4.736a9 9 0 0 0-.23.546m7.364 4.572q-.024.266-.062.596l-.146.438a.4.4 0 0 0-.018.108c-.006.475-.054.649-.115.87a4.8 4.8 0 0 0-.18 1.057c-.11 1.414-.878 2.227-2.417 2.556c-1.515.325-1.784-.496-2.02-1.221a7 7 0 0 0-.078-.227c-.215-.586-.19-1.412-.157-2.555c.016-.561-.025-1.901-.33-2.646q.006-.44.019-.892a.4.4 0 0 0-.016-.113a2 2 0 0 0-.044-.208c-.122-.428-.42-.786-.78-.935c-.142-.059-.403-.167-.717-.087c.067-.276.183-.587.309-.925l.053-.142c.06-.16.134-.325.213-.5c.426-.948 1.01-2.246.376-5.178c-.237-1.098-1.03-1.634-2.232-1.51c-.72.075-1.38.366-1.709.532a6 6 0 0 0-.196.104c.092-1.106.439-3.174 1.736-4.482a4 4 0 0 1 .303-.276a.35.35 0 0 0 .145-.064c.752-.57 1.695-.85 2.802-.833q.616.01 1.174.081c1.94.355 3.244 1.447 4.036 2.383c.814.962 1.255 1.931 1.431 2.454c-1.323-.134-2.223.127-2.68.78c-.992 1.418.544 4.172 1.282 5.496c.135.242.252.452.289.54c.24.583.551.972.778 1.256c.07.087.138.171.189.245c-.4.116-1.12.383-1.055 1.717a35 35 0 0 1-.084.815c-.046.208-.07.46-.1.766m.89-1.621c-.04-.832.27-.919.597-1.01l.135-.041a1 1 0 0 0 .134.103c.57.376 1.583.421 3.007.134c-.202.177-.519.4-.953.601c-.41.19-1.096.333-1.747.364c-.72.034-1.086-.08-1.173-.151m.57-9.271a7 7 0 0 1-.105 1.001c-.055.358-.112.728-.127 1.177c-.014.436.04.89.093 1.33c.107.887.216 1.8-.207 2.701a4 4 0 0 1-.188-.385a8 8 0 0 0-.325-.617c-.616-1.104-2.057-3.69-1.32-4.744c.38-.543 1.342-.566 2.179-.463m.228 7.013l-.085-.107l-.035-.044c.726-1.2.584-2.387.457-3.439c-.052-.432-.1-.84-.088-1.222c.013-.407.066-.755.118-1.092c.064-.415.13-.844.111-1.35a.6.6 0 0 0 .012-.19c-.046-.486-.6-1.938-1.73-3.253a7.8 7.8 0 0 0-2.688-2.04A9.3 9.3 0 0 1 17.62.746c2.052.046 3.675.814 4.824 2.283a1 1 0 0 1 .067.1c.723 1.356-.276 6.275-2.987 10.54m-8.816-6.116c-.025.18-.31.423-.621.423l-.081-.006a.8.8 0 0 1-.506-.315c-.046-.06-.12-.178-.106-.285a.22.22 0 0 1 .093-.149c.118-.089.352-.122.61-.086c.316.044.642.193.61.418m7.93-.411c.011.08-.049.2-.153.31a.72.72 0 0 1-.408.223l-.075.005c-.293 0-.541-.234-.56-.371c-.024-.177.264-.31.56-.352c.298-.042.612.009.636.185\"/>",
 "letsencrypt": "<path fill=\"currentColor\" d=\"M11.991 0a.883.883 0 0 0-.871.817v3.02a.883.883 0 0 0 .88.884a.883.883 0 0 0 .88-.88V.816A.883.883 0 0 0 11.991 0m7.705 3.109a.88.88 0 0 0-.521.174L16.8 5.231a.88.88 0 0 0 .559 1.563a.88.88 0 0 0 .56-.2l2.37-1.951a.88.88 0 0 0-.594-1.534M4.32 3.122a.883.883 0 0 0-.611 1.52l2.37 1.951a.88.88 0 0 0 .56.2v-.002a.88.88 0 0 0 .56-1.56L4.828 3.283a.9.9 0 0 0-.508-.16zm7.66 3.228a5.046 5.046 0 0 0-5.026 5.045v1.488H5.787a.967.967 0 0 0-.965.964v9.189a.967.967 0 0 0 .965.964h12.426a.967.967 0 0 0 .964-.964v-9.19a.967.967 0 0 0-.964-.963h-1.168v-1.488A5.046 5.046 0 0 0 11.98 6.35m.012 2.893a2.15 2.15 0 0 1 2.16 2.152v1.488H9.847v-1.488a2.15 2.15 0 0 1 2.145-2.152m7.382.503a.883.883 0 1 0 .07 1.763h3.027a.883.883 0 0 0 0-1.76h-3.027zM1.529 9.75a.883.883 0 0 0 0 1.76h2.999a.883.883 0 0 0 0-1.76zm10.46 6.774a1.28 1.28 0 0 1 .64 2.393v1.245a.63.63 0 0 1-1.259 0v-1.245a1.28 1.28 0 0 1 .619-2.393\"/>",
 "cloudflare": "<path d=\"M16.493 17.4c.135-.52.08-.983-.161-1.338-.215-.328-.592-.519-1.05-.519l-8.663-.109a.148.148 0 01-.135-.082c-.027-.054-.027-.109-.027-.163.027-.082.108-.164.189-.164l8.744-.11c1.05-.054 2.153-.9 2.556-1.937l.511-1.31c.027-.055.027-.11.027-.164C17.92 8.91 15.66 7 12.942 7c-2.503 0-4.628 1.638-5.381 3.903a2.432 2.432 0 00-1.803-.491c-1.21.109-2.153 1.092-2.287 2.32-.027.328 0 .628.054.9C1.56 13.688 0 15.326 0 17.319c0 .19.027.355.027.545 0 .082.08.137.161.137h15.983c.08 0 .188-.055.215-.164l.107-.437\"></path><path d=\"M19.238 11.75h-.242c-.054 0-.108.054-.135.109l-.35 1.2c-.134.52-.08.983.162 1.338.215.328.592.518 1.05.518l1.855.11c.054 0 .108.027.135.082.027.054.027.109.027.163-.027.082-.108.164-.188.164l-1.91.11c-1.05.054-2.153.9-2.557 1.937l-.134.355c-.027.055.026.137.107.137h6.592c.081 0 .162-.055.162-.137.107-.41.188-.846.188-1.31-.027-2.62-2.153-4.777-4.762-4.777\"></path>",
 "github": "<path d=\"M12 0c6.63 0 12 5.276 12 11.79-.001 5.067-3.29 9.567-8.175 11.187-.6.118-.825-.25-.825-.56 0-.398.015-1.665.015-3.242 0-1.105-.375-1.813-.81-2.181 2.67-.295 5.475-1.297 5.475-5.822 0-1.297-.465-2.344-1.23-3.169.12-.295.54-1.503-.12-3.125 0 0-1.005-.324-3.3 1.209a11.32 11.32 0 00-3-.398c-1.02 0-2.04.133-3 .398-2.295-1.518-3.3-1.209-3.3-1.209-.66 1.622-.24 2.83-.12 3.125-.765.825-1.23 1.887-1.23 3.169 0 4.51 2.79 5.527 5.46 5.822-.345.294-.66.81-.765 1.577-.69.31-2.415.81-3.495-.973-.225-.354-.9-1.223-1.845-1.209-1.005.015-.405.56.015.781.51.28 1.095 1.327 1.23 1.666.24.663 1.02 1.93 4.035 1.385 0 .988.015 1.916.015 2.196 0 .31-.225.664-.825.56C3.303 21.374-.003 16.867 0 11.791 0 5.276 5.37 0 12 0z\"></path>",
 "rust": "<path fill=\"currentColor\" d=\"m23.835 11.703l-1.008-.623l-.028-.294l.866-.807a.348.348 0 0 0-.116-.578l-1.106-.414a9 9 0 0 0-.087-.285l.69-.96a.346.346 0 0 0-.226-.544l-1.166-.19a9 9 0 0 0-.14-.261l.49-1.076a.34.34 0 0 0-.028-.336a.35.35 0 0 0-.3-.154l-1.185.041a7 7 0 0 0-.188-.227l.273-1.153a.347.347 0 0 0-.417-.417l-1.153.273l-.228-.188l.041-1.184a.344.344 0 0 0-.49-.328l-1.076.49l-.262-.14l-.19-1.167a.348.348 0 0 0-.545-.226l-.96.69a9 9 0 0 0-.285-.086L14.597.453a.348.348 0 0 0-.578-.116l-.807.867a9 9 0 0 0-.294-.028L12.295.168a.346.346 0 0 0-.59 0l-.623 1.008l-.294.028L9.98.337a.346.346 0 0 0-.578.116l-.414 1.106l-.285.086l-.959-.69a.348.348 0 0 0-.545.226l-.19 1.167a9 9 0 0 0-.262.14l-1.076-.49a.346.346 0 0 0-.49.328l.041 1.184a8 8 0 0 0-.228.187l-1.153-.272a.347.347 0 0 0-.417.417l.271 1.153l-.186.227l-1.184-.042a.346.346 0 0 0-.328.49l.49 1.077a9 9 0 0 0-.14.262l-1.166.19a.348.348 0 0 0-.226.544l.69.958l-.087.286l-1.106.414a.348.348 0 0 0-.116.578l.866.807a9 9 0 0 0-.028.294l-1.008.623a.344.344 0 0 0 0 .59l1.008.623q.012.147.028.294l-.866.807a.346.346 0 0 0 .116.578l1.106.415q.042.144.087.285l-.69.959a.345.345 0 0 0 .227.544l1.166.19q.069.132.14.262l-.49 1.076a.346.346 0 0 0 .328.49l1.183-.041q.093.115.187.227l-.27 1.154a.346.346 0 0 0 .416.417l1.153-.272q.113.096.228.187l-.041 1.184a.344.344 0 0 0 .49.327l1.076-.49q.13.073.262.14l.19 1.167a.348.348 0 0 0 .545.227l.959-.69a9 9 0 0 0 .285.086l.414 1.107a.345.345 0 0 0 .578.115l.808-.865l.294.03l.623 1.006a.347.347 0 0 0 .59 0l.623-1.007q.148-.013.294-.03l.807.866a.348.348 0 0 0 .578-.115l.414-1.107a9 9 0 0 0 .285-.087l.959.69a.345.345 0 0 0 .545-.226l.19-1.166l.262-.14l1.076.49a.347.347 0 0 0 .49-.328l-.041-1.184a7 7 0 0 0 .227-.187l1.153.272a.347.347 0 0 0 .417-.416l-.272-1.155q.095-.112.187-.227l1.184.041a.344.344 0 0 0 .328-.49l-.49-1.076q.072-.13.141-.262l1.166-.19a.348.348 0 0 0 .226-.544l-.69-.959l.087-.285l1.106-.414a.346.346 0 0 0 .116-.579l-.866-.807q.016-.147.028-.294l1.008-.624a.344.344 0 0 0 0-.589zm-6.742 8.355a.714.714 0 0 1 .299-1.396a.714.714 0 1 1-.3 1.396zm-.342-2.314a.65.65 0 0 0-.771.5l-.358 1.669a8.7 8.7 0 0 1-3.619.78a8.7 8.7 0 0 1-3.695-.815L7.95 18.21a.65.65 0 0 0-.772-.5l-1.473.317a9 9 0 0 1-.761-.898h7.167c.081 0 .136-.014.136-.088v-2.536c0-.074-.054-.088-.136-.088h-2.096v-1.608h2.268c.206 0 1.106.059 1.393 1.209c.09.353.288 1.504.424 1.873c.134.413.683 1.238 1.268 1.238h3.572a1 1 0 0 0 .13-.013a9 9 0 0 1-.813.952zm-9.914 2.28a.714.714 0 1 1-.3-1.396a.714.714 0 0 1 .3 1.396M4.117 8.997a.714.714 0 1 1-1.303.58a.714.714 0 0 1 1.304-.58m-.834 1.981l1.534-.682a.65.65 0 0 0 .33-.858l-.316-.715h1.244v5.602H3.567a8.8 8.8 0 0 1-.284-3.348zm6.734-.543V8.784h2.96c.153 0 1.08.177 1.08.87c0 .574-.712.78-1.296.78zm10.757 1.486q0 .329-.024.651h-.9c-.09 0-.127.059-.127.148v.413c0 .973-.548 1.184-1.03 1.238c-.457.052-.964-.191-1.027-.472c-.27-1.518-.72-1.843-1.43-2.403c.882-.56 1.799-1.386 1.799-2.492c0-1.193-.82-1.945-1.377-2.315c-.783-.516-1.65-.62-1.883-.62H5.468a8.77 8.77 0 0 1 4.907-2.77l1.098 1.152a.65.65 0 0 0 .918.02l1.227-1.173a8.78 8.78 0 0 1 6.004 4.276l-.84 1.898a.65.65 0 0 0 .33.859l1.618.718q.042.43.042.872zm-9.3-9.6a.713.713 0 1 1 .984 1.032a.714.714 0 0 1-.984-1.031m8.339 6.71a.71.71 0 0 1 .939-.362a.714.714 0 1 1-.94.364z\"/>"
}

function Icon(props: { name: string; class?: string }) {
  return (
    <svg
      class={`cp-i ${props.class ?? ""}`}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      innerHTML={LUCIDE[props.name]}
    />
  )
}

function Brand(props: { name: string }) {
  return (
    <svg class="cp-brand__svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd" aria-hidden="true" innerHTML={BRANDS[props.name]} />
  )
}

const STEPS = [
  { icon: "laptop", t: "Deploy from your laptop." },
  { icon: "boxes", t: "New version starts beside the old." },
  { icon: "shield-check", t: "Health check passes." },
  { icon: "zap", t: "Traffic switches. No downtime." },
  { icon: "undo-2", t: "Roll back in one command." },
  { icon: "git-pull-request", t: "PR previews expire on their own." },
]

const STRIP = [
  { icon: "laptop", t: "Install", cmd: "curl --proto '=https' --tlsv1.2 -LsSf <release-url>/crabploy-installer.sh | sh" },
  { icon: "key-round", t: "Log in", cmd: "crabploy login https://deploy.example.com" },
  { icon: "rocket", t: "Deploy", cmd: "crabploy deploy" },
]

const FEATURES = [
  { icon: "rocket", t: "Rolling deploys", b: "Health-checked rollouts. Zero downtime.", badge: "" },
  { icon: "shield-check", t: "Bad deploys rejected", b: "A failing version never gets traffic.", badge: "" },
  { icon: "undo-2", t: "Instant rollback", b: "One command to the last good version.", badge: "" },
  { icon: "git-pull-request", t: "Preview every PR", b: "Own URL per PR. Cleans itself up.", badge: "" },
  { icon: "database-backup", t: "Never lose your data", b: "Encrypted off-server backups. Rebuild on a fresh VPS.", badge: "" },
  { icon: "package", t: "Deploy 800+ apps", b: "Pick from 800+ templates.", badge: "" },
  { icon: "key-round", t: "Built for your team", b: "Logins, roles and API keys for CI.", badge: "" },
  { icon: "server", t: "Multiple machines", b: "One login, many servers.", badge: "Coming soon" },
]

const AGENT_JSON = `{"app":{"domain":"hello.example.com","health":"tcp","image":"traefik/whoami","name":"hello","port":80,"protected":false,"strategy":"bluegreen"},"dry_run":true,"env_names":[],"env_not_set":[],"ok":true,"registry_auth":false,"tag":"latest"}`

const WORKS_WITH = [
  { k: "rust", n: "Rust" },
  { k: "docker", n: "Docker" },
  { k: "postgresql", n: "PostgreSQL" },
  { k: "letsencrypt", n: "Let's Encrypt" },
  { k: "cloudflare", n: "Cloudflare R2" },
  { k: "github", n: "GitHub Actions" },
]

export default function Page() {
  let root: HTMLDivElement | undefined

  onMount(() => {
    if (!root) return
    root.classList.add("cp--js")
    const box = root.querySelector<HTMLElement>("[data-cmd]")
    const btn = root.querySelector<HTMLButtonElement>("[data-copy]")
    if (!box || !btn) return
    const label = btn.querySelector("span")
    let timer: number | undefined
    btn.addEventListener("click", async () => {
      const id = box.querySelector<HTMLInputElement>("input:checked")?.id
      const panel = box.querySelector<HTMLElement>(id === "cp-cmd-client" ? ".cp-cmd__panel--client" : ".cp-cmd__panel--server")
      const text = (panel?.innerText ?? "").trim()
      try {
        await navigator.clipboard.writeText(text)
        if (label) label.textContent = "Copied"
      } catch {
        // No clipboard access: select the text so a long press or Ctrl+C works.
        if (panel) {
          const r = document.createRange()
          r.selectNodeContents(panel)
          const s = window.getSelection()
          s?.removeAllRanges()
          s?.addRange(r)
        }
        if (label) label.textContent = "Select and copy"
      }
      window.clearTimeout(timer)
      timer = window.setTimeout(() => {
        if (label) label.textContent = "Copy"
      }, 1800)
    })
  })

  return (
    <div class="cp" ref={root}>
      <style>{css}</style>

      <div class="cp-hero">
        {/* Framing pieces. Static placeholders; the animated diagram may take their place. See DESIGN.md. */}
        <div class="cp-art" aria-hidden="true">
          <div class="cp-art__term">
            <span class="cp-art__bar"><i /><i /><i /></span>
            <code>
              $ crabploy deploy{"\n"}
              <span class="mut">health ok</span>{"\n"}
              <span class="mut">swap ok</span>
            </code>
          </div>
          <div class="cp-art__chips">
            <span class="cp-chip cp-chip--ok"><i />v2 live</span>
            <span class="cp-chip"><i />v1 standby</span>
            <span class="cp-chip cp-chip--warn"><Icon name="timer" />pr-42 · 7d</span>
          </div>
        </div>

        <div class="cp-wrap cp-hero__inner">
          <h1 class="cp-h1">
            Deploy to <span class="cp-h1__alt">your own server.</span>
          </h1>
          <p class="cp-lede">Zero-downtime deploys, rollbacks and previews from your terminal.</p>

          <div class="cp-cmd" data-cmd>
            <input type="radio" name="cp-cmd" id="cp-cmd-server" class="cp-cmd__radio" checked />
            <input type="radio" name="cp-cmd" id="cp-cmd-client" class="cp-cmd__radio" />
            <div class="cp-cmd__head">
              <div class="cp-cmd__tabs">
                <label for="cp-cmd-server">
                  <Icon name="server" /> Server
                </label>
                <label for="cp-cmd-client">
                  <Icon name="laptop" /> Laptop
                </label>
              </div>
              <button type="button" class="cp-copy" data-copy aria-live="polite">
                <Icon name="copy" />
                <span>Copy</span>
              </button>
            </div>
            <pre class="cp-cmd__panel cp-cmd__panel--server" data-text>
              <code>curl -fsSL &lt;release-url&gt;/install-server.sh | sudo sh -s -- --host deploy.example.com</code>
            </pre>
            <pre class="cp-cmd__panel cp-cmd__panel--client" data-text>
              <code>
                curl --proto '=https' --tlsv1.2 -LsSf &lt;release-url&gt;/crabploy-installer.sh | sh{"\n"}
                crabploy login https://deploy.example.com --code &lt;setup-code&gt;
              </code>
            </pre>
          </div>
          <p class="cp-small cp-small--c">
            <a href={withBasePath("/install")}>Install guide</a>
          </p>

          <div class="cp-actions">
            <a class="cp-btn cp-btn--line" href={withBasePath("/introduction")}>
              Docs
              <Icon name="arrow-right" />
            </a>
            <a class="cp-btn cp-btn--line" href="https://github.com/blankeos/crabploy" target="_blank" rel="noopener noreferrer">
              <Brand name="github" />
              GitHub
              <span class="cp-sr">(opens in a new tab)</span>
            </a>
          </div>
        </div>
      </div>

      <section class="cp-wrap cp-three" aria-labelledby="three-h">
        <h2 id="three-h" class="cp-h2">
          <Icon name="zap" />
          Three steps
        </h2>
        <ol class="cp-three__list">
          <For each={STRIP}>
            {(s, i) => (
              <li class="cp-three__item">
                <div class="cp-three__head">
                  <span class="cp-three__n">{i() + 1}</span>
                  <Icon name={s.icon} />
                  <h3>{s.t}</h3>
                </div>
                <pre class="cp-three__cmd">
                  <code>{s.cmd}</code>
                </pre>
              </li>
            )}
          </For>
        </ol>
      </section>

      <section class="cp-wrap">
        <h2 class="cp-h2">
          <Icon name="circle-check" />
          Why Crabploy
        </h2>
        <div class="cp-light">
          <Brand name="rust" />
          <div>
            <h3>Tiny Rust binary</h3>
            <p>About 5 MB. Under 5 MB of RAM at idle.</p>
            <small>Measured on Debian 12: daemon and proxy.</small>
          </div>
        </div>
        <ul class="cp-list">
          <For each={FEATURES}>
            {(x) => (
              <li>
                <h3>
                  <Icon name={x.icon} />
                  {x.t}
                  {x.badge ? <span class="cp-badge">{x.badge}</span> : null}
                </h3>
                <p>{x.b}</p>
              </li>
            )}
          </For>
        </ul>
      </section>

      <section class="cp-wrap" id="templates" aria-labelledby="tpl-h">
        <h2 id="tpl-h" class="cp-h2">
          <Icon name="package" />
          800+ templates
        </h2>
        <ul class="cp-tpl">
          <For each={templates.templates}>
            {(a) => (
              <li class="cp-tpl__item">
                <span class="cp-tpl__logo" style={`--logo:url(${withBasePath(a.logo)})`} aria-hidden="true" />
                <b>{a.name}</b>
                <small>{a.category}</small>
              </li>
            )}
          </For>
        </ul>
        <div class="cp-actions cp-actions--left">
          <a class="cp-btn cp-btn--line" href={withBasePath("/templates")}>
            All templates
            <Icon name="arrow-right" />
          </a>
        </div>
      </section>

      {/*
        HERO SLOT. The animated deploy-flow diagram goes in <div class="cp-slot__stage">.
        Wide screens (min-width 820px): width up to 1100px, viewBox 0 0 1000 430.
        Phones (below 820px): width up to 420px, viewBox 0 0 360 710.
        Replace the two placeholder SVGs; keep the section, the heading and the ordered list below
        (the list is the text equivalent of the animation). See docs-site/DESIGN.md, "Hero slot".
      */}
      <section class="cp-wrap cp-slot" id="hero-flow" aria-labelledby="flow-h">
        <h2 id="flow-h" class="cp-h2">
          <Icon name="rocket" />
          Deploy flow
        </h2>
        <div class="cp-slot__stage">
          <svg class="cp-slot__svg cp-slot__svg--wide" viewBox="0 0 1000 430" role="img" aria-label="A laptop sends a deploy to a server. Version 2 starts beside version 1.">
            <rect x="20" y="130" width="250" height="170" rx="16" class="ph-box ph-box--dark" />
            <text x="48" y="222" class="ph-code">$ crabploy deploy</text>
            <path d="M270 215 H350" class="ph-line" />
            <rect x="350" y="180" width="130" height="70" rx="14" class="ph-box" />
            <text x="415" y="222" text-anchor="middle" class="ph-label">proxy</text>
            <path d="M480 215 C 520 215 520 112 566 112" class="ph-line" />
            <path d="M480 215 C 520 215 520 216 566 216" class="ph-line ph-line--hot" />
            <rect x="540" y="30" width="440" height="370" rx="24" class="ph-frame" />
            <rect x="566" y="70" width="388" height="84" rx="14" class="ph-box" />
            <text x="592" y="118" class="ph-label">v1 standby</text>
            <rect x="566" y="174" width="388" height="84" rx="14" class="ph-box" />
            <text x="592" y="222" class="ph-label">v2 live</text>
          </svg>
          <svg class="cp-slot__svg cp-slot__svg--tall" viewBox="0 0 360 710" role="img" aria-label="A laptop sends a deploy to a server. Version 2 starts beside version 1.">
            <rect x="20" y="10" width="320" height="140" rx="16" class="ph-box ph-box--dark" />
            <text x="40" y="86" class="ph-code">$ crabploy deploy</text>
            <path d="M180 150 V196" class="ph-line" />
            <rect x="110" y="196" width="140" height="70" rx="14" class="ph-box" />
            <text x="180" y="238" text-anchor="middle" class="ph-label">proxy</text>
            <path d="M180 266 V304" class="ph-line ph-line--hot" />
            <rect x="12" y="304" width="336" height="380" rx="20" class="ph-frame" />
            <rect x="46" y="350" width="290" height="96" rx="14" class="ph-box" />
            <text x="66" y="404" class="ph-label">v1 standby</text>
            <rect x="46" y="460" width="290" height="96" rx="14" class="ph-box" />
            <text x="66" y="514" class="ph-label">v2 live</text>
          </svg>
        </div>
        <ol class="cp-steps">
          <For each={STEPS}>
            {(s, i) => (
              <li class="cp-s">
                <span class="cp-s__n">
                  <Icon name={s.icon} />
                </span>
                <span class="cp-s__t">
                  <b class="cp-sr">{i() + 1}. </b>
                  {s.t}
                </span>
              </li>
            )}
          </For>
        </ol>
      </section>

      <section class="cp-wrap cp-two">
        <div>
          <h2 class="cp-h2">
            <Icon name="file-text" />
            One file
          </h2>
          <p class="cp-p">Four lines for one service.</p>
          <figure class="cp-file">
            <figcaption>crabploy.toml</figcaption>
            <pre>
              <code>
                <span class="k">name</span>   = <span class="s">"hello"</span>
                {"\n"}
                <span class="k">image</span>  = <span class="s">"traefik/whoami"</span>
                {"\n"}
                <span class="k">domain</span> = <span class="s">"hello.example.com"</span>
                {"\n"}
                <span class="k">port</span>   = <span class="n">80</span>
                {"\n"}
                <span class="k">health</span> = <span class="s">"tcp"</span>
              </code>
            </pre>
          </figure>
        </div>
        <div>
          <h2 class="cp-h2">
            <Icon name="terminal" />
            Built for agents
          </h2>
          <p class="cp-p">Predictable JSON. No prompts. API keys for CI.</p>
          <figure class="cp-file cp-file--wrap cp-file--agent">
            <figcaption>an agent deploys</figcaption>
            <pre>
              <code>
                <span class="mut">$</span> crabploy deploy --dry-run --json{"\n"}
                <span class="json">{AGENT_JSON}</span>{"\n"}
                <span class="mut"># ok is true, so ship it</span>{"\n"}
                <span class="mut">$</span> crabploy deploy --json --yes
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section class="cp-wrap">
        <h2 class="cp-h2">
          <Icon name="package" />
          Works with
        </h2>
        <ul class="cp-brands">
          <For each={WORKS_WITH}>
            {(b) => (
              <li>
                <Brand name={b.k} />
                <span>{b.n}</span>
              </li>
            )}
          </For>
        </ul>
      </section>

      <div class="cp-foot cp-wrap">
        <CrabMark class="cp-foot__crab" />
        <p>
          Open source. <a href="https://github.com/blankeos/crabploy">github.com/blankeos/crabploy</a>
        </p>
      </div>
    </div>
  )
}

function CrabMark(props: { class?: string }) {
  return (
    <svg class={props.class} viewBox="0 0 64 64" aria-hidden="true">
      <g fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="round" stroke-linejoin="round">
        <path d="M18 27c-5-1-8-5-7-10 4 0 8 3 9 7" />
        <path d="M46 27c5-1 8-5 7-10-4 0-8 3-9 7" />
        <ellipse cx="32" cy="38" rx="15" ry="10" />
        <path d="M17 45l-4 5M24 48l-2 6M40 48l2 6M47 45l4 5" />
        <circle cx="26" cy="33" r="1.6" fill="currentColor" stroke="none" />
        <circle cx="38" cy="33" r="1.6" fill="currentColor" stroke="none" />
      </g>
    </svg>
  )
}

const css = `
.cp {
  --bg: #fbf5ec;
  --paper: #fffaf2;
  --ink: #241a13;
  --ink2: #4a3b30;
  --mute: #75655a;
  --line: #e6d9c6;
  --accent: #c2381f;
  --accent-soft: #fbe2d9;
  --ok: #2b7a49;
  --amber: #b46f0c;
  --term: #1f1712;
  --term-ink: #f3e8dc;
  --term-mute: #a99888;
  --term-key: #ffa98d;
  --term-str: #9fd8a9;
  --term-num: #f2c879;
  --card: #fffdf8;
  --ease: cubic-bezier(0.22, 0.8, 0.2, 1);
  --sans: "Bricolage Grotesque", ui-sans-serif, system-ui, sans-serif;
  --mono: "Geist Mono", ui-monospace, "SF Mono", Menlo, monospace;
  width: 100%;
  background: var(--bg);
  color: var(--ink2);
  font-family: var(--sans);
  font-size: 1.0625rem;
  line-height: 1.5;
  -webkit-font-smoothing: antialiased;
  padding-bottom: 2rem;
}
:is(.dark) .cp {
  --bg: #17110d;
  --paper: #1f1812;
  --ink: #f6ece0;
  --ink2: #d8ccbe;
  --mute: #a39182;
  --line: #3a2d24;
  --accent: #ff7d5b;
  --accent-soft: #3b2018;
  --ok: #7fd49a;
  --amber: #f0b55c;
  --term: #110c09;
  --card: #1f1812;
}
.cp *, .cp *::before, .cp *::after { box-sizing: border-box; }
.cp a { color: inherit; text-decoration-color: color-mix(in srgb, var(--accent) 55%, transparent); text-underline-offset: 0.22em; }
.cp a:hover { color: var(--accent); }
.cp :focus-visible { outline: 3px solid var(--accent); outline-offset: 3px; border-radius: 6px; }
.cp code { font-family: var(--mono); font-size: 0.88em; }
.cp-wrap { width: 100%; max-width: 1140px; margin: 0 auto; padding: 0 1.25rem; }
.cp-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
.cp-i { width: 1.15em; height: 1.15em; flex: none; vertical-align: -0.2em; }
.cp-ok { color: var(--ok); } .cp-warn { color: var(--amber); }

/* hero: centered, with framing pieces on the sides */
.cp-hero { position: relative; overflow: hidden; padding: clamp(2.2rem, 6vw, 4.2rem) 0 clamp(1.6rem, 4vw, 2.6rem); text-align: center; }
.cp-hero::before { content: ""; position: absolute; inset: 0; background-image: radial-gradient(var(--line) 1.3px, transparent 1.3px); background-size: 26px 26px; -webkit-mask-image: radial-gradient(ellipse 70% 80% at 50% 45%, #000 25%, transparent 75%); mask-image: radial-gradient(ellipse 70% 80% at 50% 45%, #000 25%, transparent 75%); opacity: 0.9; pointer-events: none; }
.cp-hero__inner { position: relative; display: flex; flex-direction: column; align-items: center; }
.cp-h1 { margin: 0; max-width: 12ch; color: var(--ink); font-size: clamp(2.8rem, 10vw, 5.6rem); font-weight: 750; line-height: 0.98; letter-spacing: -0.035em; text-wrap: balance; }
.cp-h1__alt { color: var(--accent); }
.cp-lede { max-width: 26rem; margin: 1.1rem 0 0; font-size: clamp(1.1rem, 2.6vw, 1.3rem); color: var(--ink2); text-wrap: balance; }

/* the install command */
.cp-cmd { width: 100%; max-width: 44rem; margin-top: 1.8rem; border-radius: 18px; background: var(--term); color: var(--term-ink); text-align: left; box-shadow: 0 18px 40px -22px rgba(36, 26, 19, 0.55); overflow: hidden; }
:is(.dark) .cp-cmd { box-shadow: 0 0 0 1px var(--line); }
.cp-cmd__radio { position: absolute; opacity: 0; pointer-events: none; }
.cp-cmd__head { display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; padding: 0.45rem 0.55rem 0.45rem 0.45rem; border-bottom: 1px solid rgba(255,255,255,0.09); }
.cp-cmd__tabs { display: flex; gap: 0.25rem; }
.cp-cmd__tabs label { display: inline-flex; align-items: center; gap: 0.45rem; min-height: 2.5rem; padding: 0 0.85rem; border-radius: 11px; font-size: 0.95rem; font-weight: 600; color: var(--term-mute); cursor: pointer; transition: background-color 0.18s var(--ease), color 0.18s var(--ease); }
.cp-cmd__tabs label:hover { color: var(--term-ink); }
.cp-cmd__tabs .cp-i { width: 1rem; height: 1rem; vertical-align: 0; }
#cp-cmd-server:checked ~ .cp-cmd__head label[for="cp-cmd-server"],
#cp-cmd-client:checked ~ .cp-cmd__head label[for="cp-cmd-client"] { background: rgba(255,255,255,0.1); color: var(--term-ink); }
.cp-cmd__radio:focus-visible ~ .cp-cmd__head .cp-cmd__tabs { outline: 3px solid var(--accent); outline-offset: 2px; border-radius: 12px; }
.cp-cmd__panel { display: none; margin: 0; padding: 1.1rem 1.1rem 1.25rem; font-family: var(--mono); font-size: clamp(0.84rem, 2.5vw, 0.98rem); line-height: 1.7; white-space: pre-wrap; word-break: break-word; user-select: all; -webkit-user-select: all; }
.cp-cmd__panel code { font-size: inherit; }
#cp-cmd-server:checked ~ .cp-cmd__panel--server, #cp-cmd-client:checked ~ .cp-cmd__panel--client { display: block; }
.cp-copy { display: none; align-items: center; gap: 0.45rem; min-height: 2.5rem; padding: 0 0.95rem; border: 0; border-radius: 11px; background: var(--accent); color: #fff; font: 600 0.95rem var(--sans); cursor: pointer; transition: transform 0.18s var(--ease), filter 0.18s var(--ease); }
:is(.dark) .cp-copy { color: #1a0f0a; }
.cp-copy:hover { filter: brightness(1.08); }
.cp-copy:active { transform: translateY(1px); }
.cp-copy .cp-i { width: 1rem; height: 1rem; vertical-align: 0; }
.cp--js .cp-copy { display: inline-flex; }
.cp-small--c { text-align: center; }

.cp-actions { display: flex; flex-wrap: wrap; justify-content: center; gap: 0.7rem; margin-top: 1.3rem; }
.cp-actions--left { justify-content: flex-start; margin-top: 1.2rem; }
.cp-btn { display: inline-flex; align-items: center; gap: 0.55rem; min-height: 2.75rem; padding: 0 1.1rem; border-radius: 12px; font-weight: 600; font-size: 0.98rem; text-decoration: none; border: 1.5px solid transparent; transition: transform 0.18s var(--ease), background-color 0.18s var(--ease), border-color 0.18s var(--ease); }
.cp-btn:active { transform: translateY(1px); }
.cp-btn--line { border-color: var(--line); color: var(--ink); background: var(--card); }
.cp-btn--line:hover { border-color: var(--ink); }
.cp-btn .cp-i, .cp-btn .cp-brand__svg { width: 1.05rem; height: 1.05rem; }
.cp-brand__svg { width: 1.2rem; height: 1.2rem; flex: none; }
.cp-status { margin: 1rem 0 0; font-size: 0.92rem; color: var(--mute); }
.cp-status__dot { display: inline-block; width: 0.6rem; height: 0.6rem; margin-right: 0.55rem; border-radius: 50%; border: 2px solid var(--amber); vertical-align: 0.04em; }

/* framing pieces: only on wide screens, the phone layout shows the flow below instead */
.cp-art { display: none; }
@media (min-width: 1120px) {
  .cp-art { display: block; position: absolute; inset: 0; pointer-events: none; }
  .cp-art__term { position: absolute; left: max(1.5rem, calc(50% - 560px)); top: 26%; width: 13.5rem; padding: 0.7rem 0.9rem 0.9rem; border-radius: 14px; background: var(--term); color: var(--term-ink); text-align: left; transform: rotate(-2.2deg); box-shadow: 0 16px 34px -20px rgba(36,26,19,0.5); }
  .cp-art__term code { display: block; margin-top: 0.55rem; white-space: pre; font-size: 0.82rem; line-height: 1.6; }
  .cp-art__term .mut { color: var(--term-mute); }
  .cp-art__bar { display: flex; gap: 0.3rem; } .cp-art__bar i { width: 0.5rem; height: 0.5rem; border-radius: 50%; background: #4a3c33; } .cp-art__bar i:first-child { background: var(--accent); }
  .cp-art__chips { position: absolute; right: max(1.5rem, calc(50% - 560px)); top: 24%; display: grid; gap: 0.8rem; justify-items: end; }
  .cp-chip { display: inline-flex; align-items: center; gap: 0.5rem; padding: 0.5rem 0.9rem; border-radius: 999px; background: var(--card); border: 1.5px solid var(--line); color: var(--ink); font-size: 0.92rem; font-weight: 600; box-shadow: 0 10px 24px -18px rgba(36,26,19,0.6); }
  .cp-chip i { width: 0.55rem; height: 0.55rem; border-radius: 50%; background: var(--mute); }
  .cp-chip--ok i { background: var(--ok); }
  .cp-chip--warn { color: var(--amber); }
  .cp-chip--warn .cp-i { width: 1rem; height: 1rem; vertical-align: 0; }
  .cp-chip:nth-child(2) { transform: translateX(-2.2rem); } .cp-chip:nth-child(3) { transform: translateX(0.4rem) rotate(1.5deg); }
}

/* sections */
.cp section { padding-top: clamp(2.6rem, 6vw, 4.4rem); }
.cp-h2 { display: flex; align-items: center; gap: 0.55rem; margin: 0 0 0.9rem; color: var(--ink); font-size: clamp(1.4rem, 4vw, 1.9rem); font-weight: 700; line-height: 1.1; letter-spacing: -0.02em; }
.cp-h2 .cp-i { color: var(--accent); width: 1.1em; height: 1.1em; }
.cp-p { margin: 0 0 1rem; max-width: 34rem; }
.cp-small { margin: 0.9rem 0 0; font-size: 0.95rem; color: var(--mute); }
.cp-two { display: grid; gap: clamp(2rem, 5vw, 3.5rem); }
@media (min-width: 880px) { .cp-two { grid-template-columns: 1fr 1fr; } }
.cp-two--top { align-items: start; }
.cp-h2--gap { margin-top: 2.2rem; }

/* hero slot */
.cp-slot { padding-top: clamp(1.8rem, 4vw, 2.6rem) !important; }
.cp-slot__stage { margin-top: 1rem; background: var(--paper); border: 1px solid var(--line); border-radius: 28px; padding: 1.2rem 0.8rem; color: var(--ink); }
@media (min-width: 820px) { .cp-slot__stage { padding: 1.6rem 1.4rem; } }
.cp-slot__svg { display: block; width: 100%; height: auto; margin: 0 auto; }
.cp-slot__svg--wide { display: none; max-width: 1100px; }
.cp-slot__svg--tall { display: block; max-width: 420px; }
@media (min-width: 820px) { .cp-slot__svg--wide { display: block; } .cp-slot__svg--tall { display: none; } }
.cp-slot text { font-family: var(--sans); }
.ph-box { fill: var(--card); stroke: var(--line); stroke-width: 2; }
.ph-box--dark { fill: var(--term); stroke: none; }
.ph-frame { fill: none; stroke: var(--line); stroke-width: 2; stroke-dasharray: 3 9; stroke-linecap: round; }
.ph-line { fill: none; stroke: var(--line); stroke-width: 2.5; stroke-linecap: round; }
.ph-line--hot { stroke: var(--accent); opacity: 0.6; }
.ph-label { font-size: 17px; font-weight: 650; fill: var(--ink); }
.ph-code { font-family: var(--mono) !important; font-size: 14.5px; fill: var(--term-ink); }
.cp-steps { list-style: none; margin: 1.4rem 0 0; padding: 0; display: grid; gap: 0.6rem; }
@media (min-width: 820px) { .cp-steps { grid-template-columns: repeat(3, 1fr); gap: 0.8rem 1.4rem; } }
.cp-s { display: flex; align-items: center; gap: 0.75rem; }
.cp-s__n { flex: none; width: 2.1rem; height: 2.1rem; border-radius: 50%; display: grid; place-items: center; color: var(--accent); border: 1.5px solid var(--accent); }
.cp-s__n .cp-i { width: 1.05rem; height: 1.05rem; vertical-align: 0; }
.cp-s__t { color: var(--ink); font-weight: 550; }

/* files */
.cp-file { margin: 0 0 1rem; border-radius: 16px; background: var(--term); color: var(--term-ink); overflow: hidden; max-width: 36rem; }
.cp-file figcaption { display: flex; align-items: center; gap: 0.45rem; padding: 0.6rem 1rem; font-family: var(--mono); font-size: 0.78rem; color: var(--term-mute); border-bottom: 1px solid rgba(255,255,255,0.08); }
.cp-file figcaption .cp-i { width: 0.95rem; height: 0.95rem; vertical-align: 0; }
.cp-file pre { margin: 0; padding: 1rem; overflow-x: auto; font-family: var(--mono); font-size: 0.88rem; line-height: 1.65; -webkit-overflow-scrolling: touch; user-select: all; }
.cp-file code { font-size: inherit; }
.cp-file .k { color: var(--term-key); } .cp-file .s { color: var(--term-str); } .cp-file .n { color: var(--term-num); }
.cp-file--wrap pre { white-space: pre-wrap; word-break: break-word; }

/* feature list */
.cp-list { list-style: none; margin: 1.2rem 0 0; padding: 0; display: grid; border-top: 1.5px solid var(--ink); }
.cp-list li { padding: 1rem 0; border-bottom: 1px solid var(--line); display: grid; gap: 0.2rem; }
.cp-list h3 { display: flex; align-items: center; gap: 0.6rem; margin: 0; color: var(--ink); font-size: 1.12rem; font-weight: 700; }
.cp-list h3 .cp-i { color: var(--accent); }
.cp-list p { margin: 0; padding-left: 1.75rem; }
@media (min-width: 820px) { .cp-list li { grid-template-columns: 16rem 1fr; align-items: center; gap: 2rem; } .cp-list p { padding-left: 0; } }

/* commands */
.cp-cmds { margin: 1.2rem 0 0; border-top: 1.5px solid var(--ink); }
.cp-cmds dt { margin: 0; padding-top: 0.8rem; font-family: var(--mono); font-size: 0.9rem; font-weight: 500; color: var(--ink); }
.cp-cmds dd { margin: 0.1rem 0 0; padding-bottom: 0.8rem; border-bottom: 1px solid var(--line); }

/* left out, status */
.cp-no, .cp-stat { list-style: none; margin: 1.2rem 0 0; padding: 0; border-top: 1.5px solid var(--ink); }
.cp-no li, .cp-stat li { display: flex; align-items: flex-start; gap: 0.65rem; padding: 0.75rem 0; border-bottom: 1px solid var(--line); }
.cp-no .cp-i { color: var(--accent); margin-top: 0.15em; }
.cp-stat .cp-i { margin-top: 0.15em; }

/* works with */
.cp-brands { list-style: none; margin: 1rem 0 0; padding: 0; display: flex; flex-wrap: wrap; gap: 0.7rem 1.6rem; }
.cp-brands li { display: inline-flex; align-items: center; gap: 0.55rem; color: var(--ink); font-weight: 550; }
.cp-brands .cp-brand__svg { width: 1.5rem; height: 1.5rem; color: var(--ink2); }

/* three steps */
.cp-three__list { list-style: none; margin: 1rem 0 0; padding: 0; display: grid; gap: 0.9rem; counter-reset: s; }
@media (min-width: 820px) { .cp-three__list { grid-template-columns: repeat(3, 1fr); gap: 1.1rem; } }
.cp-three__item { display: flex; flex-direction: column; gap: 0.6rem; }
.cp-three__head { display: flex; align-items: center; gap: 0.6rem; color: var(--ink); }
.cp-three__head h3 { margin: 0; font-size: 1.2rem; font-weight: 700; }
.cp-three__head .cp-i { color: var(--accent); }
.cp-three__n { width: 1.7rem; height: 1.7rem; display: grid; place-items: center; border-radius: 50%; background: var(--accent); color: #fff; font-family: var(--mono); font-size: 0.85rem; font-weight: 600; }
:is(.dark) .cp-three__n { color: #1a0f0a; }
.cp-three__cmd { flex: 1; margin: 0; padding: 0.95rem 1rem; border-radius: 14px; background: var(--term); color: var(--term-ink); font-family: var(--mono); font-size: 0.86rem; line-height: 1.6; white-space: pre-wrap; word-break: break-word; user-select: all; }
.cp-three__cmd code { font-size: inherit; }

/* light callout and badge */
.cp-light { display: flex; align-items: center; gap: 1.1rem; margin-top: 1.2rem; padding: 1.1rem 1.3rem; border-radius: 20px; background: var(--accent-soft); color: var(--ink); }
.cp-light .cp-brand__svg { width: 3rem; height: 3rem; flex: none; color: var(--accent); }
.cp-light h3 { margin: 0; font-size: 1.25rem; font-weight: 700; }
.cp-light p { margin: 0.1rem 0 0; font-size: 1.05rem; }
.cp-light small { display: block; margin-top: 0.2rem; color: var(--mute); font-size: 0.8rem; }
.cp-badge { margin-left: 0.4rem; padding: 0.12rem 0.6rem; border-radius: 999px; background: var(--accent); color: #fff; font-size: 0.7rem; font-weight: 700; letter-spacing: 0.06em; text-transform: uppercase; }
:is(.dark) .cp-badge { color: #1a0f0a; }
.cp-file--agent .mut { color: var(--term-mute); }
.cp-file--agent .json { color: var(--term-str); word-break: break-all; }

/* template gallery */
.cp-tpl { list-style: none; margin: 1.1rem 0 0; padding: 0; display: grid; grid-template-columns: repeat(3, 1fr); gap: 0.6rem; }
@media (min-width: 640px) { .cp-tpl { grid-template-columns: repeat(5, 1fr); gap: 0.75rem; } }
.cp-tpl__item { display: flex; flex-direction: column; align-items: center; gap: 0.15rem; padding: 0.95rem 0.4rem 0.8rem; border-radius: 16px; background: var(--card); border: 1px solid var(--line); text-align: center; color: var(--ink2); transition: color 0.2s var(--ease), border-color 0.2s var(--ease), transform 0.2s var(--ease); }
.cp-tpl__item:hover { color: var(--accent); border-color: var(--accent); transform: translateY(-2px); }
.cp-tpl__logo { width: 2rem; height: 2rem; margin-bottom: 0.45rem; background: currentColor; -webkit-mask: var(--logo) center / contain no-repeat; mask: var(--logo) center / contain no-repeat; }
.cp-tpl__item b { color: var(--ink); font-size: 0.92rem; font-weight: 650; line-height: 1.2; }
.cp-tpl__item small { color: var(--mute); font-size: 0.72rem; letter-spacing: 0.04em; text-transform: uppercase; }

.cp-foot { display: flex; align-items: center; gap: 0.8rem; padding-top: 3.5rem; padding-bottom: 1rem; color: var(--mute); font-size: 0.95rem; }
.cp-foot p { margin: 0; }
.cp-foot__crab { width: 2.2rem; height: 2.2rem; flex: none; color: var(--accent); }

@media (prefers-reduced-motion: no-preference) {
  .cp-hero > * { animation: cp-in 0.6s var(--ease) both; }
  .cp-hero > *:nth-child(2) { animation-delay: 0.06s; }
  .cp-hero > *:nth-child(3) { animation-delay: 0.12s; }
  .cp-hero > *:nth-child(4) { animation-delay: 0.18s; }
}
@keyframes cp-in { from { opacity: 0; transform: translateY(8px); } to { opacity: 1; transform: none; } }
`
