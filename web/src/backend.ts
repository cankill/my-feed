import type { Backend } from './api'
import { http } from './http'
import { phone } from './phone'

export const backend: Backend = import.meta.env.VITE_BACKEND === 'phone' ? phone : http
