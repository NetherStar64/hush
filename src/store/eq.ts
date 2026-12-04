import { create } from "zustand";

interface EqModalStore {
  open: boolean;
  openModal: () => void;
  closeModal: () => void;
  toggleModal: () => void;
}

export const useEqModal = create<EqModalStore>((set) => ({
  open: false,
  openModal: () => set({ open: true }),
  closeModal: () => set({ open: false }),
  toggleModal: () => set((state) => ({ open: !state.open })),
}));
