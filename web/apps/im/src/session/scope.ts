/** Lossless identity confirmed by the platform and the current Wire2 handshake. */
export interface ConfirmedImScope {
  readonly appId: string;
  readonly userId: string;
  readonly deviceRef: string;
}

/** The minimal current-device metadata the authenticated workspace can render. */
export interface CurrentDeviceSession { expiresAt: string }

/** A native device binding visible to the signed-in account. */
export interface ManagedDevice {
  deviceKeyRef: string;
  isCurrent: boolean;
  revision: string;
  platform?: string;
  lastRegisteredAt?: string;
}

/** Lists and ends device bindings through the current account's authority. */
export interface DeviceManagement {
  list(): Promise<ManagedDevice[]>;
  logout(device: ManagedDevice): Promise<void>;
}
