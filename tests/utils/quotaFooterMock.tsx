import { vi } from "vitest";

/** 每个额度组件替身被渲染时记一笔：(来源种类, 收到的 props)。 */
export const footerProps = vi.fn();

/** 额度组件的替身：只把自己代表的来源种类写出来。 */
export const quotaFooterMock = (kind: string) =>
  function QuotaFooterMock(props: Record<string, unknown>) {
    footerProps(kind, props);
    return <div data-testid="quota-footer">{kind}</div>;
  };
