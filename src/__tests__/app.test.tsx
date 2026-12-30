import { render, screen, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import type { Settings } from "../lib/types";
import { defaultSettings, mockBackend } from "../test/mockBackend";

// The Tauri bridge is replaced by an in-memory backend that mirrors the real shell.
vi.mock("@tauri-apps/api/core", async () => {
  const mod = await import("../test/mockBackend");
  return {
    invoke: (cmd: string, args?: Record<string, unknown>) => mod.mockBackend.invoke(cmd, args),
  };
});
vi.mock("@tauri-apps/api/event", async () => {
  const mod = await import("../test/mockBackend");
  return {
    listen: async (event: string, handler: (e: { payload: unknown }) => void) =>
      mod.mockBackend.listen(event, handler),
  };
});

beforeEach(() => {
  mockBackend.reset();
  // The tests in this file assert the Chinese copy explicitly: the mock OS language is zh and
  // Settings.language defaults to "system", so the effective UI language is Chinese.
  mockBackend.systemLanguage = "zh";
});

// Scope queries to <main> so the footer never collides with page text.
function ui() {
  return within(screen.getByRole("main"));
}

async function removeAllPhotos(user: UserEvent) {
  let buttons = ui().queryAllByRole("button", { name: /移除/ });
  while (buttons.length > 0) {
    await user.click(buttons[0]);
    buttons = ui().queryAllByRole("button", { name: /移除/ });
  }
}

async function goToLearn(user: UserEvent) {
  render(<App />);
  expect(await ui().findByText("先确认相机可用")).toBeInTheDocument();
  await user.click(ui().getByRole("button", { name: /下一步：学习目标人物/ }));
  expect(await ui().findByRole("heading", { name: "学习目标人物" })).toBeInTheDocument();
}

describe("first-run camera wizard", () => {
  it("blocks next when no camera is found and allows continuing after a successful re-check", async () => {
    mockBackend.camera = { state: "no_camera" };
    const user = userEvent.setup();
    render(<App />);

    expect(await ui().findByText("未检测到相机")).toBeInTheDocument();
    expect(ui().getByText(/确认相机已连接并插稳/)).toBeInTheDocument();
    expect(ui().getByRole("button", { name: /下一步：学习目标人物/ })).toBeDisabled();
    expect(ui().getByText("相机连接成功后才能继续。")).toBeInTheDocument();

    mockBackend.camera = { state: "connected", name: "Logitech BRIO" };
    await user.click(ui().getByRole("button", { name: /重新检测/ }));

    expect(await ui().findByText("相机已连接：Logitech BRIO")).toBeInTheDocument();
    const next = ui().getByRole("button", { name: /下一步：学习目标人物/ });
    expect(next).toBeEnabled();
    await user.click(next);
    expect(await ui().findByRole("heading", { name: "学习目标人物" })).toBeInTheDocument();
  });

  it("shows privacy guidance and opens the camera privacy settings when access is denied", async () => {
    mockBackend.camera = { state: "access_denied" };
    const user = userEvent.setup();
    render(<App />);

    expect(await ui().findByText("无法访问相机")).toBeInTheDocument();
    expect(
      ui().getByText(
        "请在 Windows 设置 → 隐私和安全性 → 相机 中打开「允许桌面应用访问相机」，然后返回重新检测。",
      ),
    ).toBeInTheDocument();
    expect(ui().getByRole("button", { name: /下一步：学习目标人物/ })).toBeDisabled();

    await user.click(ui().getByRole("button", { name: /打开相机隐私设置/ }));
    expect(mockBackend.privacyOpened).toBe(1);
  });
});

describe("learning wizard", () => {
  it("reports bad photos, validates the name, saves a profile and rejects duplicate names", async () => {
    const user = userEvent.setup();
    await goToLearn(user);

    // No face.
    mockBackend.photoScenario = "no_face";
    mockBackend.nextPicked = ["C:\\photos\\a.jpg"];
    await user.click(ui().getByRole("button", { name: /选择照片/ }));
    expect(await ui().findByText("未检测到人脸", { selector: ".badge" })).toBeInTheDocument();
    expect(ui().getByText("未检测到人脸，请更换清晰的正面照片")).toBeInTheDocument();
    expect(ui().getByRole("button", { name: /保存档案/ })).toBeDisabled();
    await removeAllPhotos(user);

    // Multiple faces.
    mockBackend.photoScenario = "multiple_faces";
    mockBackend.nextPicked = ["C:\\photos\\group.jpg"];
    await user.click(ui().getByRole("button", { name: /选择照片/ }));
    expect(await ui().findByText("检测到多张人脸", { selector: ".badge" })).toBeInTheDocument();
    expect(
      ui().getByText("检测到多张人脸，请提供仅包含目标人物的单人照"),
    ).toBeInTheDocument();
    await removeAllPhotos(user);

    // Unsupported format.
    mockBackend.photoScenario = "ok";
    mockBackend.nextPicked = ["C:\\photos\\note.txt"];
    await user.click(ui().getByRole("button", { name: /选择照片/ }));
    expect(await ui().findByText("格式不支持", { selector: ".badge" })).toBeInTheDocument();
    expect(ui().getByText("仅支持 JPG / JPEG / PNG / BMP / WebP 格式")).toBeInTheDocument();
    await removeAllPhotos(user);

    // Blurry photo: accepted but with a quality warning.
    mockBackend.photoScenario = "blurry";
    mockBackend.nextPicked = ["C:\\photos\\blur.jpg"];
    await user.click(ui().getByRole("button", { name: /选择照片/ }));
    expect(await ui().findByText("照片偏模糊，可能影响识别效果")).toBeInTheDocument();
    await removeAllPhotos(user);

    // Two good photos.
    mockBackend.photoScenario = "ok";
    mockBackend.nextPicked = ["C:\\photos\\a.jpg", "C:\\photos\\b.jpg"];
    await user.click(ui().getByRole("button", { name: /选择照片/ }));
    expect(await ui().findAllByText("已通过")).toHaveLength(2);
    expect(ui().getAllByAltText(/人脸裁剪预览/)).toHaveLength(2);
    expect(ui().getByText("可用于学习：2 张")).toBeInTheDocument();

    // Empty name is rejected in-app (no window.alert).
    await user.click(ui().getByRole("button", { name: /保存档案/ }));
    expect(await ui().findByText("请输入姓名（1–30 个字符）")).toBeInTheDocument();
    expect(mockBackend.profiles).toHaveLength(0);

    // Save with a valid name.
    await user.type(ui().getByLabelText("目标人物姓名"), "张伟");
    await user.click(ui().getByRole("button", { name: /保存档案/ }));
    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    expect(mockBackend.profiles).toHaveLength(1);
    expect(mockBackend.profiles[0].name).toBe("张伟");
    expect(ui().getByRole("radio", { name: /张伟/ })).toBeChecked();
    expect(ui().getByText("已保存档案「张伟」")).toBeInTheDocument();

    // Second profile with a duplicate name is rejected.
    await user.click(ui().getByRole("button", { name: /学习新目标人物/ }));
    mockBackend.nextPicked = ["C:\\photos\\c.jpg"];
    await user.click(ui().getByRole("button", { name: /选择照片/ }));
    expect(await ui().findAllByText("已通过")).toHaveLength(1);
    await user.type(ui().getByLabelText("目标人物姓名"), "  张伟  ");
    await user.click(ui().getByRole("button", { name: /保存档案/ }));
    expect(await ui().findByText("已存在同名档案，请换一个名字")).toBeInTheDocument();
    expect(mockBackend.profiles).toHaveLength(1);
  }, 60_000);
});

describe("home and detection", () => {
  it("starts detection, pauses/resumes, shows alerts, updates settings, handles camera loss and stops", async () => {
    mockBackend.makeProfile("p1", "张伟");
    const user = userEvent.setup();
    render(<App />);

    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    expect(ui().getByRole("radio", { name: /张伟/ })).toBeChecked();
    expect(ui().getByText("相机已连接：Logitech BRIO")).toBeInTheDocument();

    await user.click(ui().getByRole("button", { name: /开始检测/ }));
    expect(await ui().findByRole("heading", { name: "检测面板" })).toBeInTheDocument();
    expect(ui().getByText("启动扫描中")).toBeInTheDocument();
    expect(ui().getByText("张伟")).toBeInTheDocument();
    expect(ui().queryByRole("img")).not.toBeInTheDocument();

    await user.click(ui().getByRole("button", { name: /暂停检测/ }));
    expect(await ui().findByText("已暂停")).toBeInTheDocument();
    expect(ui().getByText("张伟")).toBeInTheDocument();
    expect(ui().getByRole("button", { name: /恢复检测/ })).toBeInTheDocument();

    await user.click(ui().getByRole("button", { name: /恢复检测/ }));
    expect(await ui().findByText("启动扫描中")).toBeInTheDocument();

    // Alert event -> in-app toast (the native popup is covered by the shell self-test).
    mockBackend.triggerAlert();
    expect(await screen.findByText(/发现目标：/)).toBeInTheDocument();
    expect(screen.getByText("14:32:05")).toBeInTheDocument();

    // Settings opened from the detection panel; changes are applied immediately.
    await user.click(ui().getByRole("button", { name: /设置/ }));
    expect(await ui().findByRole("heading", { name: "设置" })).toBeInTheDocument();
    const sound = ui().getByRole("switch", { name: "提示音" });
    expect(sound).toBeChecked();
    await user.click(sound);
    expect(sound).not.toBeChecked();
    expect(mockBackend.settings.sound).toBe(false);

    expect(ui().getByRole("radio", { name: /平衡/ })).toBeChecked();
    await user.click(ui().getByRole("radio", { name: /宽松/ }));
    expect(mockBackend.settings.sensitivity).toBe("lenient");

    const autostart = ui().getByRole("switch", { name: "开机自启" });
    expect(autostart).not.toBeChecked();
    await user.click(autostart);
    expect(autostart).toBeChecked();
    expect(mockBackend.settings.autostart).toBe(true);
    expect(mockBackend.updateSettingsCalls).toHaveLength(3);

    // Back returns to the detection panel.
    await user.click(ui().getByRole("button", { name: /返回/ }));
    expect(await ui().findByRole("heading", { name: "检测面板" })).toBeInTheDocument();

    // Camera lost -> warning, pause hidden, stop still available.
    mockBackend.simulateCameraLost();
    expect(await ui().findByText("相机已断开，重连中…")).toBeInTheDocument();
    expect(ui().queryByRole("button", { name: /暂停检测/ })).not.toBeInTheDocument();
    expect(ui().getByText(/相机已断开：请检查 USB 连接/)).toBeInTheDocument();

    // Camera recovers on its own -> back to scanning.
    mockBackend.recoverCamera();
    expect(await ui().findByText("启动扫描中")).toBeInTheDocument();

    await user.click(ui().getByRole("button", { name: /停止检测/ }));
    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    expect(mockBackend.engine.state).toBe("stopped");
  }, 60_000);

  it("disables start when the camera is unavailable and offers the privacy shortcut", async () => {
    mockBackend.makeProfile("p1", "张伟");
    mockBackend.camera = { state: "access_denied" };
    const user = userEvent.setup();
    render(<App />);

    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    expect(ui().getByText("无法访问相机")).toBeInTheDocument();
    expect(ui().getByRole("button", { name: /开始检测/ })).toBeDisabled();
    expect(ui().getByText("相机未连接，暂时无法开始检测。请先按上方提示处理。")).toBeInTheDocument();

    await user.click(ui().getByRole("button", { name: /打开相机隐私设置/ }));
    expect(mockBackend.privacyOpened).toBe(1);

    mockBackend.camera = { state: "connected", name: "Logitech BRIO" };
    await user.click(ui().getByRole("button", { name: /重新检测/ }));
    expect(await ui().findByText("相机已连接：Logitech BRIO")).toBeInTheDocument();
    expect(ui().getByRole("button", { name: /开始检测/ })).toBeEnabled();
  });

  it("deletes profiles only after in-app confirmation and returns to first-run when empty", async () => {
    mockBackend.makeProfile("p1", "张伟");
    mockBackend.makeProfile("p2", "李娜");
    const user = userEvent.setup();
    render(<App />);

    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();

    // Cancel keeps the profile.
    await user.click(ui().getByRole("button", { name: "删除档案 张伟" }));
    let dialog = await ui().findByRole("dialog");
    expect(within(dialog).getByText(/将删除「张伟」/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(ui().queryByRole("dialog")).not.toBeInTheDocument();
    expect(ui().getByRole("radio", { name: /张伟/ })).toBeInTheDocument();
    expect(mockBackend.profiles).toHaveLength(2);

    // Confirm deletes and moves selection to the remaining profile.
    await user.click(ui().getByRole("button", { name: "删除档案 张伟" }));
    dialog = await ui().findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "删除档案" }));
    expect(await ui().findByText("档案已删除")).toBeInTheDocument();
    expect(ui().queryByRole("radio", { name: /张伟/ })).not.toBeInTheDocument();
    expect(ui().getByRole("radio", { name: /李娜/ })).toBeChecked();
    expect(mockBackend.profiles).toHaveLength(1);

    // Deleting the last profile returns to the first-run camera step.
    await user.click(ui().getByRole("button", { name: "删除档案 李娜" }));
    dialog = await ui().findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "删除档案" }));
    expect(await ui().findByText("先确认相机可用")).toBeInTheDocument();
    expect(mockBackend.profiles).toHaveLength(0);
  });

  it("lists corrupt profile files and resets them only after confirmation", async () => {
    mockBackend.makeProfile("p1", "张伟");
    mockBackend.corrupt = [{ id: "bad-profile", detail: "DPAPI decrypt failed" }];
    const user = userEvent.setup();
    render(<App />);

    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    expect(ui().getByText("发现损坏的档案文件")).toBeInTheDocument();
    expect(ui().getByText("bad-profile")).toBeInTheDocument();
    expect(ui().getByText("DPAPI decrypt failed")).toBeInTheDocument();

    await user.click(ui().getByRole("button", { name: "重置档案" }));
    const dialog = await ui().findByRole("dialog");
    expect(within(dialog).getByText(/将删除损坏的档案文件「bad-profile」/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(ui().queryByRole("dialog")).not.toBeInTheDocument();
    expect(ui().getByText("发现损坏的档案文件")).toBeInTheDocument();

    await user.click(ui().getByRole("button", { name: "重置档案" }));
    const confirm = await ui().findByRole("dialog");
    await user.click(within(confirm).getByRole("button", { name: "重置档案" }));
    expect(await ui().findByText("已重置损坏的档案")).toBeInTheDocument();
    expect(ui().queryByText("发现损坏的档案文件")).not.toBeInTheDocument();
    expect(mockBackend.corrupt).toHaveLength(0);
    // The readable profile is untouched.
    expect(mockBackend.profiles).toHaveLength(1);
    expect(ui().getByRole("radio", { name: /张伟/ })).toBeInTheDocument();
  });
});

describe("hardening: engine failures and camera reasons", () => {
  it("shows a readable banner when the detection engine fails at runtime and clears it", async () => {
    mockBackend.makeProfile("p1", "张伟");
    const user = userEvent.setup();
    render(<App />);
    await screen.findByRole("heading", { name: "选择检测目标" });
    await user.click(screen.getByRole("button", { name: /开始检测/ }));
    expect(await screen.findByRole("heading", { name: "检测面板" })).toBeInTheDocument();

    const message = "识别组件加载失败，检测已停止。请重新启动应用后重试；若仍失败，请重新安装应用。";
    mockBackend.failEngine(message);
    const banner = await screen.findByRole("alert");
    expect(banner).toHaveTextContent("检测已停止");
    expect(banner).toHaveTextContent(message);
    // The engine is stopped, so the UI returns to the home page and the tray is no longer monitoring.
    expect(await screen.findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    expect(mockBackend.engine.state).toBe("stopped");

    await user.click(within(banner).getByRole("button", { name: "知道了" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(mockBackend.engineError).toBeNull();
  });

  it("restores the last engine error banner after the window is reopened", async () => {
    mockBackend.makeProfile("p1", "张伟");
    mockBackend.engineError =
      "识别组件加载失败，检测已停止。请重新启动应用后重试；若仍失败，请重新安装应用。";
    render(<App />);
    const banner = await screen.findByRole("alert");
    expect(banner).toHaveTextContent("识别组件加载失败");
    expect(await screen.findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
  });

  it("explains Busy and AccessDenied camera failures in the detection panel", async () => {
    mockBackend.makeProfile("p1", "张伟");
    const user = userEvent.setup();
    render(<App />);
    await screen.findByRole("heading", { name: "选择检测目标" });
    await user.click(screen.getByRole("button", { name: /开始检测/ }));
    expect(await screen.findByRole("heading", { name: "检测面板" })).toBeInTheDocument();

    mockBackend.setCameraLost({ state: "busy" });
    expect(await screen.findByText("相机被占用，重试中")).toBeInTheDocument();
    expect(screen.getByText(/请关闭正在使用相机的程序/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /暂停检测/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /停止检测/ })).toBeInTheDocument();

    mockBackend.setCameraLost({ state: "access_denied" });
    expect(await screen.findByText("无法访问相机，重试中")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /打开相机隐私设置/ }));
    expect(mockBackend.privacyOpened).toBe(1);

    mockBackend.setCameraLost({ state: "no_camera" });
    expect(await screen.findByText("相机已断开，重连中…")).toBeInTheDocument();
  });
});

describe("settings: time settings", () => {
  async function goToSettings(user: UserEvent) {
    mockBackend.makeProfile("p1", "张伟");
    render(<App />);
    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    await user.click(ui().getByRole("button", { name: /设置/ }));
    expect(await ui().findByRole("heading", { name: "设置" })).toBeInTheDocument();
  }

  async function setNumber(user: UserEvent, label: string, value: string) {
    const input = ui().getByLabelText(label);
    await user.clear(input);
    if (value) {
      await user.type(input, value);
    }
  }

  it("shows the seven time settings with units, ranges and defaults", async () => {
    const user = userEvent.setup();
    await goToSettings(user);
    expect(ui().getByLabelText("离开后重新布防（秒）")).toHaveValue(30);
    expect(ui().getByLabelText("确认窗口（毫秒）")).toHaveValue(1000);
    expect(ui().getByLabelText("启动扫描时长（秒）")).toHaveValue(5);
    expect(ui().getByLabelText("活跃转待机（秒）")).toHaveValue(3);
    expect(ui().getByLabelText("进入深度休眠（秒）")).toHaveValue(300);
    expect(ui().getByLabelText("待机心跳检测间隔（秒）")).toHaveValue(45);
    expect(ui().getByLabelText("提醒弹窗自动关闭（秒）")).toHaveValue(10);
    // Chinese explanations: units, ranges, defaults and the 300 = 5 minutes hint.
    expect(ui().getByText(/5–300 秒，默认 30/)).toBeInTheDocument();
    expect(ui().getByText(/300 = 5 分钟/)).toBeInTheDocument();
    expect(ui().getByText(/窗口内需连续命中 2 次/)).toBeInTheDocument();
    expect(ui().getByText(/单帧高置信仍可立即提醒/)).toBeInTheDocument();
    expect(ui().getByText(/自动关闭；下一次弹窗起生效/)).toBeInTheDocument();
    // No save until the user presses the save button.
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
  });

  it("saves valid time settings and persists every field", async () => {
    const user = userEvent.setup();
    await goToSettings(user);
    await setNumber(user, "离开后重新布防（秒）", "15");
    await setNumber(user, "确认窗口（毫秒）", "800");
    await setNumber(user, "启动扫描时长（秒）", "8");
    await setNumber(user, "活跃转待机（秒）", "5");
    await setNumber(user, "进入深度休眠（秒）", "120");
    await setNumber(user, "待机心跳检测间隔（秒）", "20");
    await setNumber(user, "提醒弹窗自动关闭（秒）", "6");
    await user.click(ui().getByRole("button", { name: "保存时间设置" }));
    expect(await ui().findByText("时间设置已保存")).toBeInTheDocument();
    expect(mockBackend.updateSettingsCalls).toHaveLength(1);
    expect(mockBackend.settings).toMatchObject({
      sound: true,
      sensitivity: "balanced",
      autostart: false,
      leave_cooldown_secs: 15,
      confirm_window_ms: 800,
      scan_duration_secs: 8,
      active_exit_after_secs: 5,
      deep_idle_after_secs: 120,
      heartbeat_secs: 20,
      popup_auto_close_secs: 6,
    });
    // The returned Settings update the form; later immediate toggles keep the saved timing values.
    expect(ui().getByLabelText("离开后重新布防（秒）")).toHaveValue(15);
    await user.click(ui().getByRole("switch", { name: "提示音" }));
    expect(mockBackend.settings.sound).toBe(false);
    expect(mockBackend.settings.leave_cooldown_secs).toBe(15);
    expect(mockBackend.settings.deep_idle_after_secs).toBe(120);
    expect(mockBackend.updateSettingsCalls).toHaveLength(2);
    expect(ui().getByLabelText("离开后重新布防（秒）")).toHaveValue(15);
  });

  it("rejects out-of-range and cross-field values inline without saving", async () => {
    const user = userEvent.setup();
    await goToSettings(user);
    // Range violation.
    await setNumber(user, "离开后重新布防（秒）", "301");
    await user.click(ui().getByRole("button", { name: "保存时间设置" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(/离开后重新布防需在 5–300 秒之间/);
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
    // Fix the range but break the cross-field rule: deep idle >= active exit + 5.
    await setNumber(user, "离开后重新布防（秒）", "30");
    await setNumber(user, "活跃转待机（秒）", "40");
    await setNumber(user, "进入深度休眠（秒）", "42");
    await user.click(ui().getByRole("button", { name: "保存时间设置" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(
      /进入深度休眠时间必须不少于「活跃转待机」\+5 秒/,
    );
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
    // Empty / non-numeric input is rejected as well.
    await setNumber(user, "进入深度休眠（秒）", "");
    await user.click(ui().getByRole("button", { name: "保存时间设置" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(/进入深度休眠需为整数/);
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
    expect(mockBackend.settings).toMatchObject({ leave_cooldown_secs: 30, deep_idle_after_secs: 300 });
    // "恢复为已保存值" restores the saved settings and clears the inline error.
    await user.click(ui().getByRole("button", { name: "恢复为已保存值" }));
    expect(ui().getByLabelText("离开后重新布防（秒）")).toHaveValue(30);
    expect(ui().getByLabelText("活跃转待机（秒）")).toHaveValue(3);
    expect(ui().getByLabelText("进入深度休眠（秒）")).toHaveValue(300);
    expect(ui().queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows the shell-side error inline when the backend rejects a save", async () => {
    const user = userEvent.setup();
    await goToSettings(user);
    const realInvoke = mockBackend.invoke.bind(mockBackend);
    mockBackend.invoke = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "update_settings") {
        throw new Error("进入深度休眠时间必须不少于「活跃转待机」+5 秒（当前 30 秒与 40 秒，至少需 45 秒）");
      }
      return realInvoke(cmd, args);
    };
    await setNumber(user, "活跃转待机（秒）", "40");
    await setNumber(user, "进入深度休眠（秒）", "30");
    await user.click(ui().getByRole("button", { name: "保存时间设置" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(/进入深度休眠时间必须不少于「活跃转待机」\+5 秒/);
    expect(mockBackend.settings.leave_cooldown_secs).toBe(30);
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
    mockBackend.invoke = realInvoke;
  });
});

// ---------------------------------------------------------------------------
// Bilingual UI (zh / en), language setting, legacy settings and rollback.
// ---------------------------------------------------------------------------
const CJK = /[\u3400-\u9fff]/;

function mainEl(): HTMLElement {
  return screen.getByRole("main");
}

/** Assert the visible copy contains no untranslated CJK (user data / intentional labels allowed). */
function expectNoCjk(el: HTMLElement, allowed: RegExp[] = []): void {
  let text = el.textContent ?? "";
  for (const re of allowed) text = text.replace(re, "");
  const match = text.match(CJK);
  expect(
    match,
    `unexpected CJK ${JSON.stringify(match?.[0])} near: ${JSON.stringify(text.slice(Math.max(0, (match?.index ?? 0) - 40), (match?.index ?? 0) + 40))}`,
  ).toBeNull();
}

/** A settings object from an older shell that has no `language` field (legacy settings contract). */
function legacySettings(): Settings {
  const legacy: Partial<Settings> = { ...defaultSettings() };
  delete legacy.language;
  return legacy as Settings;
}

describe("i18n: English interface, language switch and legacy settings", () => {
  it("renders the main pages in English with locale-formatted dates and no untranslated CJK", async () => {
    mockBackend.camera = { state: "no_camera" };
    mockBackend.settings.language = "en";
    mockBackend.photoScenario = "ok";
    const user = userEvent.setup();
    render(<App />);

    // First-run camera page.
    expect(
      await ui().findByRole("heading", { name: "First, confirm the camera is available" }),
    ).toBeInTheDocument();
    expect(ui().getByText("No camera detected")).toBeInTheDocument();
    expect(ui().getByRole("button", { name: "Next: enroll the target person" })).toBeDisabled();
    expectNoCjk(mainEl());
    expect(document.documentElement.lang).toBe("en");
    expect(document.title).toBe("Boss Detector — Desktop Alerts");

    // Connect the camera -> learn page.
    mockBackend.camera = { state: "connected", name: "Logitech BRIO" };
    await user.click(ui().getByRole("button", { name: "Check again" }));
    expect(await ui().findByText("Camera connected: Logitech BRIO")).toBeInTheDocument();
    expectNoCjk(mainEl());
    await user.click(ui().getByRole("button", { name: "Next: enroll the target person" }));
    expect(await ui().findByRole("heading", { name: "Enroll target person" })).toBeInTheDocument();
    mockBackend.nextPicked = ["C:\\photos\\a.jpg"];
    await user.click(ui().getByRole("button", { name: "Choose photos" }));
    expect(await ui().findAllByText("Passed")).toHaveLength(1);
    expectNoCjk(mainEl());
    await user.type(ui().getByLabelText("Target person’s name"), "Zhang Wei");
    await user.click(ui().getByRole("button", { name: "Save profile" }));

    // Home page: locale-formatted creation date (en-US), no CJK.
    expect(await ui().findByRole("heading", { name: "Choose a detection target" })).toBeInTheDocument();
    expect(ui().getByRole("radio", { name: /Zhang Wei/ })).toBeChecked();
    expect(ui().getByText("1 enrolled photos · 1 face features · created 12/29/2026, 10:00")).toBeInTheDocument();
    expect(ui().getByText("Saved profile “Zhang Wei”")).toBeInTheDocument();
    expectNoCjk(mainEl());

    // Delete confirmation dialog in English.
    await user.click(ui().getByRole("button", { name: "Delete profile Zhang Wei" }));
    const dialog = await ui().findByRole("dialog");
    expect(within(dialog).getByText("Delete profile?")).toBeInTheDocument();
    expect(within(dialog).getByText(/This deletes “Zhang Wei” and all of its face features/)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeInTheDocument();
    expectNoCjk(dialog);
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

    // Settings: the language control itself is intentionally bilingual ("Language / 语言", "中文").
    await user.click(ui().getByRole("button", { name: "Settings" }));
    expect(await ui().findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(ui().getByLabelText("Language / 语言")).toHaveValue("en");
    expect(ui().getByRole("switch", { name: "Alert sound" })).toBeChecked();
    expect(ui().getByRole("radio", { name: /Balanced/ })).toBeChecked();
    expect(ui().getByLabelText("Re-arm after leaving (sec)")).toHaveValue(30);
    expect(ui().getByText(/5–300 sec, default 30/)).toBeInTheDocument();
    expectNoCjk(mainEl(), [/中文/g, /语言/g]);
    await user.click(ui().getByRole("button", { name: "Back" }));

    // Detection panel + alert toast (12h clock in en-US).
    await user.click(ui().getByRole("button", { name: "Start detection" }));
    expect(await ui().findByRole("heading", { name: "Detection" })).toBeInTheDocument();
    expect(ui().getByText("Starting scan")).toBeInTheDocument();
    expect(ui().getByText("Zhang Wei")).toBeInTheDocument();
    expectNoCjk(mainEl());
    mockBackend.triggerAlert();
    expect(await screen.findByText(/Target detected:/)).toBeInTheDocument();
    expect(screen.getByText("02:32:05 PM")).toBeInTheDocument();
    await user.click(ui().getByRole("button", { name: "Pause detection" }));
    expect(await ui().findByText("Paused")).toBeInTheDocument();
    expectNoCjk(mainEl());
    await user.click(ui().getByRole("button", { name: "Resume detection" }));
    expect(await ui().findByText("Starting scan")).toBeInTheDocument();
    // Camera lost reasons in English.
    mockBackend.simulateCameraLost();
    expect(await ui().findByText("Camera disconnected, reconnecting…")).toBeInTheDocument();
    expect(ui().getByText(/Camera disconnected: check the USB connection/)).toBeInTheDocument();
    expectNoCjk(mainEl());
    mockBackend.recoverCamera();
    await user.click(ui().getByRole("button", { name: "Stop detection" }));
    expect(await ui().findByRole("heading", { name: "Choose a detection target" })).toBeInTheDocument();
    expectNoCjk(mainEl());
  }, 60_000);

  it("switches language from settings, persists it, keeps the timing draft and refreshes state", async () => {
    mockBackend.makeProfile("p1", "张伟");
    mockBackend.corrupt = [{ id: "bad-profile", detail: "read error" }];
    const user = userEvent.setup();
    render(<App />);
    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    // Produce a local notice on the home page (must be cleared when the language changes).
    await user.click(ui().getByRole("button", { name: "重置档案" }));
    const resetDialog = await ui().findByRole("dialog");
    await user.click(within(resetDialog).getByRole("button", { name: "重置档案" }));
    expect(await ui().findByText("已重置损坏的档案")).toBeInTheDocument();
    // Open settings; the language selector starts at the saved default "system".
    await user.click(ui().getByRole("button", { name: /设置/ }));
    expect(await ui().findByRole("heading", { name: "设置" })).toBeInTheDocument();
    expect(ui().getByLabelText("语言 / Language")).toHaveValue("system");
    // Unsaved timing draft (invalid on purpose) + a Chinese inline error.
    const cooldown = ui().getByLabelText("离开后重新布防（秒）");
    await user.clear(cooldown);
    await user.type(cooldown, "301");
    await user.click(ui().getByRole("button", { name: "保存时间设置" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(/离开后重新布防需在 5–300 秒之间/);
    // Switch to English: immediately applied.
    await user.selectOptions(ui().getByLabelText("语言 / Language"), "en");
    expect(await ui().findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    // Persisted via update_settings, merged with the SAVED settings (not the 301 draft).
    expect(mockBackend.settings.language).toBe("en");
    expect(mockBackend.settings.leave_cooldown_secs).toBe(30);
    expect(mockBackend.updateSettingsCalls).toHaveLength(1);
    expect(mockBackend.updateSettingsCalls[0]).toMatchObject({
      language: "en",
      leave_cooldown_secs: 30,
      confirm_window_ms: 1000,
      sound: true,
      sensitivity: "balanced",
      autostart: false,
    });
    // Document metadata follows the language.
    expect(document.documentElement.lang).toBe("en");
    expect(document.title).toBe("Boss Detector — Desktop Alerts");
    // The unsaved timing draft survived the switch (still 301, not reset to 30).
    expect(ui().getByLabelText("Re-arm after leaving (sec)")).toHaveValue(301);
    // The stale error from the previous language was cleared.
    expect(ui().queryByRole("alert")).not.toBeInTheDocument();
    // Backend-backed state was re-fetched after the switch.
    const calls = mockBackend.invokeCalls;
    const after = calls.slice(calls.lastIndexOf("update_settings") + 1);
    for (const cmd of [
      "get_camera_status",
      "get_engine_status",
      "list_profiles",
      "get_corrupt_profiles",
      "get_engine_error",
    ]) {
      expect(after, `expected a re-fetch of ${cmd}`).toContain(cmd);
    }
    // Home in English; the old Chinese notice is gone.
    await user.click(ui().getByRole("button", { name: "Back" }));
    expect(await ui().findByRole("heading", { name: "Choose a detection target" })).toBeInTheDocument();
    expect(ui().queryByText("已重置损坏的档案")).not.toBeInTheDocument();
    expect(ui().queryByText("Corrupt profile reset")).not.toBeInTheDocument();
    expect(ui().getByRole("radio", { name: /张伟/ })).toBeInTheDocument();
    // Switching back to Chinese from the English settings page.
    await user.click(ui().getByRole("button", { name: "Settings" }));
    expect(await ui().findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    await user.selectOptions(ui().getByLabelText("Language / 语言"), "zh");
    expect(await ui().findByRole("heading", { name: "设置" })).toBeInTheDocument();
    expect(mockBackend.settings.language).toBe("zh");
    expect(document.documentElement.lang).toBe("zh-CN");
    expect(document.title).toBe("Boss Detector — 桌面提醒");
    expect(ui().getByRole("switch", { name: "提示音" })).toBeChecked();
  }, 60_000);

  it("follows the system language: settings.language = system and get_system_language = en", async () => {
    mockBackend.systemLanguage = "en";
    mockBackend.makeProfile("p1", "Zhang Wei");
    render(<App />);
    expect(await ui().findByRole("heading", { name: "Choose a detection target" })).toBeInTheDocument();
    expect(mockBackend.invokeCalls).toContain("get_system_language");
    expect(document.documentElement.lang).toBe("en");
    // The saved preference is still "system".
    expect(mockBackend.settings.language).toBe("system");
    await userEvent.setup().click(ui().getByRole("button", { name: "Settings" }));
    expect(await ui().findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(ui().getByLabelText("Language / 语言")).toHaveValue("system");
  });

  it("treats old settings without a language field as system and upgrades it on change", async () => {
    mockBackend.systemLanguage = "en";
    mockBackend.settings = legacySettings();
    mockBackend.makeProfile("p1", "Zhang Wei");
    const user = userEvent.setup();
    render(<App />);
    // Legacy settings + system language en -> English interface.
    expect(await ui().findByRole("heading", { name: "Choose a detection target" })).toBeInTheDocument();
    await user.click(ui().getByRole("button", { name: "Settings" }));
    expect(await ui().findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(ui().getByLabelText("Language / 语言")).toHaveValue("system");
    // Choosing Chinese writes a full, normalized settings object incl. the new language field.
    await user.selectOptions(ui().getByLabelText("Language / 语言"), "zh");
    expect(await ui().findByRole("heading", { name: "设置" })).toBeInTheDocument();
    expect(mockBackend.settings.language).toBe("zh");
    expect(mockBackend.updateSettingsCalls).toHaveLength(1);
    expect(mockBackend.updateSettingsCalls[0]).toMatchObject({
      language: "zh",
      sound: true,
      sensitivity: "balanced",
      autostart: false,
      leave_cooldown_secs: 30,
      confirm_window_ms: 1000,
      scan_duration_secs: 5,
      active_exit_after_secs: 3,
      deep_idle_after_secs: 300,
      heartbeat_secs: 45,
      popup_auto_close_secs: 10,
    });
  });

  it("falls back to Chinese when an older shell lacks get_system_language", async () => {
    mockBackend.settings = legacySettings();
    mockBackend.makeProfile("p1", "张伟");
    const originalInvoke = mockBackend.invoke.bind(mockBackend);
    mockBackend.invoke = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "get_system_language") throw new Error("unknown command: get_system_language");
      return originalInvoke(cmd, args);
    };
    try {
      render(<App />);
      expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
      expect(document.documentElement.lang).toBe("zh-CN");
      expect(ui().getByRole("radio", { name: /张伟/ })).toBeChecked();
    } finally {
      delete (mockBackend as unknown as { invoke?: unknown }).invoke;
    }
  });

  it("rolls back the language choice and shows a localized error when saving fails", async () => {
    mockBackend.makeProfile("p1", "张伟");
    const user = userEvent.setup();
    render(<App />);
    expect(await ui().findByRole("heading", { name: "选择检测目标" })).toBeInTheDocument();
    await user.click(ui().getByRole("button", { name: /设置/ }));
    expect(await ui().findByRole("heading", { name: "设置" })).toBeInTheDocument();
    // Failure while Chinese: message in Chinese, selection rolls back to the saved value.
    mockBackend.updateSettingsError = "disk full";
    await user.selectOptions(ui().getByLabelText("语言 / Language"), "en");
    expect(await ui().findByRole("alert")).toHaveTextContent("切换语言失败，请重试。");
    expect(ui().getByRole("heading", { name: "设置" })).toBeInTheDocument();
    expect(ui().getByLabelText("语言 / Language")).toHaveValue("system");
    expect(mockBackend.settings.language).toBe("system");
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
    expect(document.documentElement.lang).toBe("zh-CN");
    // Retrying succeeds -> English, error cleared.
    mockBackend.updateSettingsError = null;
    await user.selectOptions(ui().getByLabelText("语言 / Language"), "en");
    expect(await ui().findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(mockBackend.settings.language).toBe("en");
    expect(ui().queryByRole("alert")).not.toBeInTheDocument();
    // Failure while English: message in English, English stays selected.
    mockBackend.updateSettingsError = "disk full";
    await user.selectOptions(ui().getByLabelText("Language / 语言"), "zh");
    expect(await ui().findByRole("alert")).toHaveTextContent("Could not change the language. Please try again.");
    expect(ui().getByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(ui().getByLabelText("Language / 语言")).toHaveValue("en");
    expect(mockBackend.settings.language).toBe("en");
    expect(document.documentElement.lang).toBe("en");
  }, 60_000);

  it("shows English validation errors for time settings (range, cross-field, non-integer)", async () => {
    mockBackend.systemLanguage = "en";
    mockBackend.makeProfile("p1", "Zhang Wei");
    const user = userEvent.setup();
    render(<App />);
    expect(await ui().findByRole("heading", { name: "Choose a detection target" })).toBeInTheDocument();
    await user.click(ui().getByRole("button", { name: "Settings" }));
    expect(await ui().findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    const setNumber = async (label: string, value: string) => {
      const input = ui().getByLabelText(label);
      await user.clear(input);
      if (value) await user.type(input, value);
    };
    await setNumber("Re-arm after leaving (sec)", "301");
    await user.click(ui().getByRole("button", { name: "Save timing settings" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(
      "Re-arm after leaving must be between 5 and 300 sec (currently 301)",
    );
    expectNoCjk(mainEl(), [/中文/g, /语言/g]);
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
    await setNumber("Re-arm after leaving (sec)", "30");
    await setNumber("Active to standby (sec)", "40");
    await setNumber("Enter deep standby (sec)", "30");
    await user.click(ui().getByRole("button", { name: "Save timing settings" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(
      "Deep standby must be at least Active to standby + 5 seconds (currently 30 s; minimum 45 s)",
    );
    await setNumber("Enter deep standby (sec)", "");
    await user.click(ui().getByRole("button", { name: "Save timing settings" }));
    expect(await ui().findByRole("alert")).toHaveTextContent(
      "Enter deep standby must be a whole number (30–3600 sec)",
    );
    expect(mockBackend.updateSettingsCalls).toHaveLength(0);
    // A valid English save persists and confirms in English.
    await setNumber("Enter deep standby (sec)", "120");
    await setNumber("Active to standby (sec)", "5");
    await user.click(ui().getByRole("button", { name: "Save timing settings" }));
    expect(await ui().findByText("Timing settings saved")).toBeInTheDocument();
    expect(mockBackend.settings.deep_idle_after_secs).toBe(120);
    expect(mockBackend.settings.active_exit_after_secs).toBe(5);
    expectNoCjk(mainEl(), [/中文/g, /语言/g]);
  }, 60_000);
});

