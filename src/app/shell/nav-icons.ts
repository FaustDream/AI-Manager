// 底部主导航图标表：能力页按 id 取，搜索 / 日志这类动作也走同一张表。
// 全部来自 lucide-react（ISC 许可，免费图标库），不与其他图标集混用风格。
import {
  Blocks,
  Clapperboard,
  Download,
  ListTodo,
  MessagesSquare,
  ScrollText,
  Search,
  Settings,
  ShoppingBag,
  SlidersHorizontal,
  Users,
  Wallet,
} from 'lucide-react';
import type { LucideIcon } from 'lucide-react';

const MAP: Record<string, LucideIcon> = {
  'account-center': Wallet,
  'account-config': SlidersHorizontal,
  sessions: MessagesSquare,
  hub: Blocks,
  dida: ListTodo,
  catalog: Clapperboard,
  downloader: Download,
  orders: ShoppingBag,
  logs: ScrollText,
  settings: Settings,
  search: Search,
};

export function navIcon(id: string) {
  return MAP[id] ?? Users;
}
