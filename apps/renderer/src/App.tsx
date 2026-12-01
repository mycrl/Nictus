import { Route, Routes } from "react-router-dom";

import NodesPage from "./pages/Nodes";
import StreamPage from "./pages/Stream";

export default function App() {
    return (
        <Routes>
            <Route path='/' element={<NodesPage />} />
            <Route path='/stream/:sessionId' element={<StreamPage />} />
        </Routes>
    );
}
