# 第 52 阶段 · Windows 硬编超时与峰值码率实测

[test.39](./51-candidate-39.md) 已于 12 月 16 日 23:58 部署。Windows 设备卡片升级后确认授权保留，提示解锁后更新服务，锁屏期间未发起安装。以下改动在 test.39 之后，未进入这个包。

## 等待事件

旧实现的 [GetEvent(0)](https://learn.microsoft.com/en-us/windows/win32/api/mfobjects/nf-mfobjects-imfmediaeventgenerator-getevent) 会阻塞，循环中的一秒截止时间实际不能中断它。使用 [BeginGetEvent](https://learn.microsoft.com/en-us/windows/win32/api/mfobjects/nf-mfobjects-imfmediaeventgenerator-begingetevent) 和 [EndGetEvent](https://learn.microsoft.com/en-us/windows/win32/api/mfobjects/nf-mfobjects-imfmediaeventgenerator-endgetevent) 订阅一次事件，编码线程按剩余时间等待。超时后禁止重复订阅。回调持有独立的句柄和结果，不读取编码器指针。

在 RTX 3060 Laptop 实机对两种硬件 MFT 分别取到输入请求后留空。等待输出分别在 1006.56、1011.13 ms 返回 0x80070102。再次等待都直接返回相同错误，释放成功，随后重新创建编码器并完成四组滚动。测试边界仅为异步事件，未模拟系统驱动挂死。

## 画质与延迟

使用[第 24 阶段](./24-nvenc-quality.md)的 GDI 双栏代码、细线与同一组 1080p 滚动，直接调用实际 MFT。目标平均 4 Mbps，PeakConstrainedVBR 配置峰值 6 Mbps，60 FPS 时基。关键帧在 Mac 上由 VideoToolbox 硬解，全部为 1920 × 1080。下表质量为左栏 RGB PSNR，耗时为首帧后 120 帧编码调用均值。

| 格式 | 码控 | 关键帧字节 | 后 120 帧字节 | 最大后续帧字节 | 左栏 dB | 原版 ms | 本版 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| AVC | CBR | 220787 | 962172 | 242452 | 23.64 | 3.603 | 3.689 |
| AVC | VBR | 268330 | 1049514 | 309054 | 24.57 | 3.325 | 3.544 |
| HEVC | CBR | 220256 | 1007527 | 245338 | 23.56 | 3.513 | 3.726 |
| HEVC | VBR | 276346 | 1036622 | 295472 | 24.57 | 3.388 | 3.610 |

在设置输入类型后重申平均码率，驱动回读从 7,331,282 变为 4,000,000，四组输出字节数与原版相同。短序列不能证明长期码率或瞬时峰值符合配置。VBR 获得约 1 dB 提升，首帧增加 22% 至 25%，细线仍未保留。保持 CBR 默认。实验中非阻塞查询加 Sleep(1) 的均值达 15.40 至 15.59 ms，已弃用。

Windows x64 release 交叉构建、格式及规格检查通过。回退可单独撤销本提交，恢复无等待上限的同步取事件逻辑。
