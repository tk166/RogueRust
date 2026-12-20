// HUD：用 `@react-three/uikit`（plan P1 明确要求），**不碰 DOM**。
//
// ⚠️ 已知限制（P1 的实测结论之一）：uikit 的默认字体是 Inter，**没有中文字形**。所以这一层
// 只放**数字与拉丁字母**（HP、能量、回合），中文标签放在 DOM 覆盖层。
// 这不是偷懒：它正是"3D 文字要中文字形图集"这条结论的直接证据 —— 详见 `docs/ui-next-p1.md`。

import { Container, Fullscreen, Text } from "@react-three/uikit";

export interface HudProps {
  hp: number;
  maxHp: number;
  block: number;
  energy: number;
  maxEnergy: number;
  turn: number;
  phase: string;
  onEndTurn: () => void;
  onOpenModal: () => void;
}

export function Hud({
  hp,
  maxHp,
  block,
  energy,
  maxEnergy,
  turn,
  phase,
  onEndTurn,
  onOpenModal,
}: HudProps) {
  const energyRatio = maxEnergy > 0 ? Math.max(0, Math.min(1, energy / maxEnergy)) : 0;
  const energyFillPct = `${Math.round(energyRatio * 100)}%` as `${number}%`;
  const energyFillColor = energy > maxEnergy ? "#4f7a24" : "#9c6717";

  return (
    <Fullscreen flexDirection="column" justifyContent="space-between" padding={12}>
      {/* 顶栏：HP / 格挡 / 能量（带进度条背景）/ 回合 */}
      <Container flexDirection="row" gap={10} alignItems="center" flexWrap="wrap">
        <Container
          backgroundColor="#101820"
          borderRadius={8}
          paddingX={14}
          paddingY={8}
          minWidth={128}
          flexShrink={0}
          justifyContent="center"
        >
          <Text fontSize={18} color="#ff9d8a" fontWeight="bold" whiteSpace="pre">
            {`HP ${hp}/${maxHp}`}
          </Text>
        </Container>
        <Container
          backgroundColor="#101820"
          borderRadius={8}
          paddingX={18}
          paddingY={8}
          minWidth={116}
          flexShrink={0}
          justifyContent="center"
        >
          <Text fontSize={18} color="#8ac6ff" fontWeight="bold" whiteSpace="pre">
            {`BLK ${block}`}
          </Text>
        </Container>
        <Container
          positionType="relative"
          overflow="hidden"
          backgroundColor="#1b1812"
          borderRadius={8}
          borderWidth={1.5}
          borderColor={energy > 0 ? "#e6b450" : "#444e5c"}
          paddingX={16}
          paddingY={8}
          minWidth={118}
          flexShrink={0}
          justifyContent="center"
          alignItems="center"
        >
          {energyRatio > 0 && (
            <Container
              positionType="absolute"
              positionLeft={0}
              positionTop={0}
              positionBottom={0}
              width={energyFillPct}
              backgroundColor={energyFillColor}
            />
          )}
          <Text
            fontSize={18}
            color={energy > 0 ? "#fff3cc" : "#8b96a6"}
            fontWeight="bold"
            whiteSpace="pre"
            zIndexOffset={1}
          >
            {`EN ${energy}/${maxEnergy}`}
          </Text>
        </Container>
        <Container
          backgroundColor="#101820"
          borderRadius={8}
          paddingX={14}
          paddingY={8}
          minWidth={98}
          flexShrink={0}
          justifyContent="center"
        >
          <Text fontSize={16} color="#b8c7d6" whiteSpace="pre">
            {`TURN ${turn}`}
          </Text>
        </Container>
      </Container>

      {/* 右下角独立醒目大号「结束回合」按钮：与左下角设置彻底分离，且避开手牌扇形区防误触 */}
      <Container
        positionType="absolute"
        positionRight={18}
        positionBottom={18}
        backgroundColor="#2c5e34"
        borderRadius={14}
        borderWidth={2.5}
        borderColor="#9ee88f"
        paddingX={24}
        paddingY={14}
        minWidth={154}
        justifyContent="center"
        alignItems="center"
        onClick={onEndTurn}
        hover={{ backgroundColor: "#3a7a44", borderColor: "#c8ffba" }}
      >
        <Text fontSize={21} color="#f0ffea" fontWeight="bold" whiteSpace="pre">
          END TURN
        </Text>
      </Container>

      {/* 左下角低调底栏：phase 与 SETTINGS 单独靠左，彻底与右侧 END TURN 隔离 */}
      <Container flexDirection="row" gap={10} justifyContent="flex-start" alignItems="center">
        <Container
          backgroundColor="#1b2733"
          borderRadius={8}
          paddingX={14}
          paddingY={8}
          flexShrink={0}
          onClick={onOpenModal}
          hover={{ backgroundColor: "#243543" }}
        >
          <Text fontSize={15} color="#cfe0ef" fontWeight="bold" whiteSpace="pre">
            SETTINGS
          </Text>
        </Container>
        <Container backgroundColor="#0d141b" borderRadius={8} paddingX={10} paddingY={6} flexShrink={0}>
          <Text fontSize={13} color="#6f8ba8" whiteSpace="pre">
            {`phase: ${phase}`}
          </Text>
        </Container>
      </Container>
    </Fullscreen>
  );
}
