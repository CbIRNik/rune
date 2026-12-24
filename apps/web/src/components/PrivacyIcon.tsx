import React from 'react';
import { Flame, Lock, Radio, Shield } from 'lucide-react';
import { PRIVACY_META, PrivacyLevel } from '../types/rune';

interface PrivacyIconProps {
  level: PrivacyLevel;
  size?: number;
}

export const PrivacyIcon: React.FC<PrivacyIconProps> = ({ level, size = 12 }) => {
  const color = PRIVACY_META[level].colorVar;

  switch (level) {
    case 'common':
      return <Shield size={size} color={color} strokeWidth={1.75} />;
    case 'shadow':
      return <Radio size={size} color={color} strokeWidth={1.75} />;
    case 'secret':
      return <Lock size={size} color={color} strokeWidth={1.75} />;
    case 'super_secret':
      return <Flame size={size} color={color} strokeWidth={1.75} />;
  }
};
