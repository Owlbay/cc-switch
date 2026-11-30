import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CopyQuotaDiagnosticsButton } from "@/components/settings/CopyQuotaDiagnosticsButton";
import { server } from "../msw/server";

const mocks = vi.hoisted(() => ({
  copyText: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("@/lib/clipboard", () => ({ copyText: mocks.copyText }));
vi.mock("@/lib/toast", () => ({
  toast: { success: mocks.toastSuccess, error: mocks.toastError },
}));

describe("CopyQuotaDiagnosticsButton", () => {
  beforeEach(() => {
    mocks.copyText.mockReset().mockResolvedValue(undefined);
    mocks.toastSuccess.mockReset();
    mocks.toastError.mockReset();
  });

  it("copies the backend's snapshot list with ids masked, then says so", async () => {
    server.use(
      http.post("http://tauri.local/quota_store_snapshot", () =>
        HttpResponse.json({
          manualOnly: true,
          entries: [
            {
              key: {
                kind: "account",
                service: "claude",
                accountId: "work-account:org-12345",
              },
              shape: "subscription",
              success: false,
              lastSuccessAt: null,
              lastAttemptAt: 1,
              failure: "loginExpired",
              shown: true,
            },
          ],
          sources: [
            {
              app: "claude",
              providerId: "claude-official-card",
              key: {
                kind: "account",
                service: "claude",
                accountId: "work-account:org-12345",
              },
              displayKind: "claudeAccount",
              officialApi: true,
            },
          ],
        }),
      ),
    );
    render(<CopyQuotaDiagnosticsButton />);

    await userEvent.click(screen.getByRole("button"));

    await waitFor(() => expect(mocks.copyText).toHaveBeenCalledTimes(1));
    const copied = mocks.copyText.mock.calls[0][0] as string;
    expect(copied).toContain("account service=claude id=work…2345");
    expect(copied).toContain("failure=loginExpired");
    expect(copied).toContain("manual-only: on");
    expect(copied).toContain(
      "card app=claude id=clau…card | display=claudeAccount | official=yes",
    );
    expect(copied).not.toContain("work-account:org-12345");
    expect(copied).not.toContain("claude-official-card");
    expect(mocks.toastSuccess).toHaveBeenCalledWith(
      "settings.advanced.logConfig.quotaDiagnosticsCopied",
    );
  });

  it("reports a failed copy instead of claiming success", async () => {
    server.use(
      http.post("http://tauri.local/quota_store_snapshot", () =>
        HttpResponse.json({ manualOnly: false, entries: [], sources: [] }),
      ),
    );
    mocks.copyText.mockRejectedValue(new Error("clipboard busy"));
    render(<CopyQuotaDiagnosticsButton />);

    await userEvent.click(screen.getByRole("button"));

    await waitFor(() => expect(mocks.toastError).toHaveBeenCalledTimes(1));
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
  });
});
