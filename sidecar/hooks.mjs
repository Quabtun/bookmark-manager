/**
 * 侧车启动前置钩子：node --import ./hooks.mjs node-host.mjs
 * 必须在加载 electron/main/*.js 之前注册 resolve 钩子。
 */
import { register } from 'node:module'

register('./loader.mjs', import.meta.url)
