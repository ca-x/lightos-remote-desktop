# Mac 硬编滚动时的关键帧间隔

在 VideoToolbox 会话准备前设置可选的 [MaxKeyFrameInterval](https://developer.apple.com/documentation/videotoolbox/kvtcompressionpropertykey_maxkeyframeinterval)，取配置编码帧率的两倍。它按帧计数，实际间隔跟随送入帧率。设备不支持该参数时沿用系统策略。首帧、切换显示器及丢包恢复仍可强制请求关键帧。

M4、Brave、WebRTC、H.264、1920 × 1080、编码时钟 120 FPS、观看端约 60 Hz。AppKit 窗口滚动同一份代码并绘制递增标记，浏览器每秒核对一次画布标记，统计连续约 11 秒内发生新绘制的刷新回调。浏览器总计数包含约 3 秒预热。

| 样本 | 已解码关键帧 | 接收字节 | 画布绘制 FPS | 有新画面的刷新 FPS |
|---|---:|---:|---:|---:|
| mm92a | 28 | 5,380,183 | 58.0 | 53.4 |
| mm93a | 4 | 3,168,351 | 58.6 | 54.5 |

两次采样均无接收端丢帧及 PLI。拥塞控制自动调节码率，流量差异不能全部归因于关键帧。未验证等画质节省比例。最长刷新间隔 117.6 ms，未达到 58 FPS。
